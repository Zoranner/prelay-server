mod adapter;
mod fetch;
mod reservation;
mod shared;

pub(crate) use fetch::{fetch_quota_body, fetch_quota_url_body};
pub(crate) use reservation::{estimate_tokens, QuotaReservations, ReservationGuard};

use std::{
    collections::HashMap,
    sync::{atomic::AtomicU64, Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use base64::Engine;
use chrono::Utc;
use prelay_protocol::{
    ProviderQuota, ProviderQuotaMode, ProviderQuotaResponse, QuotaError, QuotaErrorCode,
    QuotaWindow, QuotaWindowKind,
};
use sha2::{Digest, Sha256};

use crate::{
    domain::catalog::{CatalogQuota, ProviderCatalog, QuotaAdapterKind},
    error::AppError,
    store::{
        entity::identity::provider_configs as identity_provider_configs,
        storage::{parse_share_quota, Storage, StorageError},
    },
};

const CACHE_TTL: Duration = Duration::from_secs(60);
/// 错误读数按连续失败次数退避，避免上游故障期间每次刷新都同步请求。
const ERROR_BACKOFF: [Duration; 4] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
];
const PROVIDER_TIMEOUT: Duration = Duration::from_secs(4);
const LAST_GOOD_TTL: Duration = Duration::from_secs(5 * 60);

#[derive(Clone)]
pub struct QuotaService {
    client: reqwest::Client,
    catalog: Arc<ProviderCatalog>,
    cache: Arc<Mutex<QuotaCache>>,
    last_good: Arc<Mutex<HashMap<CacheKey, LastGood>>>,
    reservations: QuotaReservations,
    ttl: Duration,
}

#[derive(Default)]
struct QuotaCache {
    entries: HashMap<CacheKey, CacheEntry>,
    /// 按缓存键累计的连续失败次数，成功读数清零。
    failures: HashMap<CacheKey, u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    provider_id: String,
    base_url: String,
    url: String,
    key_digest: String,
}

struct CacheEntry {
    inserted_at: Instant,
    ttl: Duration,
    quota: ProviderQuota,
}

#[derive(Clone)]
struct LastGood {
    at: Instant,
    quota: ProviderQuota,
}

impl QuotaService {
    pub fn new(client: reqwest::Client, catalog: Arc<ProviderCatalog>) -> Self {
        Self {
            client,
            catalog,
            cache: Arc::new(Mutex::new(QuotaCache::default())),
            last_good: Arc::new(Mutex::new(HashMap::new())),
            reservations: QuotaReservations::default(),
            ttl: CACHE_TTL,
        }
    }

    pub(crate) fn track_recording_sequences(
        &mut self,
        durable_sequence: Arc<AtomicU64>,
        applied_sequence: Arc<AtomicU64>,
    ) {
        self.reservations
            .track_sequences(durable_sequence, applied_sequence);
    }

    pub async fn list_for_identity(
        &self,
        storage: &Storage,
        identity_id: &str,
    ) -> Result<Vec<ProviderQuotaResponse>, StorageError> {
        let providers = storage.list_visible_provider_records(identity_id).await?;
        let identity_id = identity_id.to_string();
        let now = Utc::now();
        let results: Vec<Result<ProviderQuotaResponse, StorageError>> =
            futures::future::join_all(providers.into_iter().map(|visible| {
                let identity_id = identity_id.clone();
                async move {
                    let (mode, quota) = if visible.is_owner {
                        (
                            ProviderQuotaMode::Own,
                            self.external_quota(
                                storage,
                                &visible.owner_identity_id,
                                &visible.provider,
                            )
                            .await,
                        )
                    } else {
                        match visible.provider.share_quota_json.as_deref() {
                            Some(json) => {
                                let rule = parse_share_quota(json)?;
                                // 共享额度的起算点：指定用户用授权时间，全部用户用 Provider 创建时间。
                                let since = visible
                                    .grant
                                    .as_ref()
                                    .map(|grant| grant.created_at.as_str())
                                    .unwrap_or(visible.provider.created_at.as_str());
                                let mut windows = shared::windows(
                                    storage,
                                    &visible.provider.id,
                                    &identity_id,
                                    since,
                                    &rule,
                                    now,
                                )
                                .await?;
                                self.reservations.apply_pending(
                                    &visible.provider.id,
                                    &identity_id,
                                    &mut windows,
                                );
                                (
                                    ProviderQuotaMode::SharedLimited,
                                    ProviderQuota {
                                        plan: None,
                                        windows,
                                        balance: None,
                                        error: None,
                                        read_at: Some(now.to_rfc3339()),
                                        stale: false,
                                    },
                                )
                            }
                            None => (
                                ProviderQuotaMode::SharedUnlimited,
                                self.external_quota(
                                    storage,
                                    &visible.owner_identity_id,
                                    &visible.provider,
                                )
                                .await,
                            ),
                        }
                    };
                    Ok(ProviderQuotaResponse {
                        provider_id: visible.provider.id.clone(),
                        owner_identity_id: visible.owner_identity_id.clone(),
                        owner_display_name: visible.owner_display_name.clone(),
                        mode,
                        quota,
                        updated_at: Some(Utc::now().to_rfc3339()),
                    })
                }
            }))
            .await;
        let mut responses = Vec::with_capacity(results.len());
        for result in results {
            responses.push(result?);
        }
        Ok(responses)
    }

    pub(crate) async fn reserve(
        &self,
        storage: &Storage,
        provider_id: &str,
        identity_id: &str,
        tokens: i64,
    ) -> Result<ReservationGuard, AppError> {
        self.reservations
            .reserve(storage, provider_id, identity_id, tokens)
            .await
    }

    async fn external_quota(
        &self,
        storage: &Storage,
        owner_identity_id: &str,
        provider: &identity_provider_configs::Model,
    ) -> ProviderQuota {
        let Some(catalog_provider) = self.catalog.provider(&provider.provider_type) else {
            return quota_with_error(QuotaErrorCode::Unsupported, "该供应商没有接入额度接口");
        };
        let Some(quota) = catalog_provider.quota.as_ref() else {
            return quota_with_error(QuotaErrorCode::Unsupported, "该供应商没有接入额度接口");
        };
        if quota.adapter == QuotaAdapterKind::AlwaysFull {
            return always_full_quota();
        }
        let api_key = match storage
            .decrypt_provider_key(owner_identity_id, &provider.id)
            .await
        {
            Ok(api_key) => api_key,
            Err(_) => {
                return quota_with_error(QuotaErrorCode::Unconfigured, "无法读取供应商额度凭据")
            }
        };
        self.snapshot(provider, quota, &api_key).await
    }

    async fn snapshot(
        &self,
        provider: &identity_provider_configs::Model,
        quota: &CatalogQuota,
        api_key: &str,
    ) -> ProviderQuota {
        let key = cache_key(&provider.id, &provider.base_url, &quota.url, api_key);
        if let Some(cached) = self.lock_cache().get(&key) {
            return cached;
        }
        let result = tokio::time::timeout(PROVIDER_TIMEOUT, async {
            match quota.adapter {
                QuotaAdapterKind::DeepSeekBalance => {
                    adapter::deepseek::fetch(&self.client, &provider.base_url, quota, api_key).await
                }
                QuotaAdapterKind::MiniMaxPlan => {
                    adapter::minimax::fetch(&self.client, &provider.base_url, quota, api_key).await
                }
                QuotaAdapterKind::GlmCodingPlan => {
                    adapter::glm::fetch(&self.client, &provider.base_url, quota, api_key).await
                }
                QuotaAdapterKind::KimiCodeUsages => {
                    adapter::kimi::fetch(&self.client, &provider.base_url, quota, api_key).await
                }
                QuotaAdapterKind::CommandCodeCredits => {
                    adapter::commandcode::fetch(&self.client, &provider.base_url, quota, api_key)
                        .await
                }
                QuotaAdapterKind::OpenCodeGoUsage => {
                    adapter::opencode::fetch(&self.client, &provider.base_url, quota, api_key).await
                }
                QuotaAdapterKind::AlwaysFull => Ok(always_full_quota()),
            }
        })
        .await;
        let result = match result {
            Ok(result) => result,
            Err(_) => Err(quota_error(QuotaErrorCode::Unreachable, "额度查询超时")),
        };
        let mut quota = match result {
            Ok(quota) => quota,
            Err(error) => ProviderQuota {
                plan: None,
                windows: Vec::new(),
                balance: None,
                error: Some(error),
                read_at: None,
                stale: false,
            },
        };
        quota.read_at = Some(Utc::now().to_rfc3339());
        let error_code = quota.error.as_ref().map(|error| error.code);
        if let Some(error_code) = error_code {
            let ttl = self.lock_cache().record_failure(&key);
            if matches!(
                error_code,
                QuotaErrorCode::Unreachable | QuotaErrorCode::InvalidResponse
            ) {
                if let Some(mut last) = self.last_good(&key) {
                    last.stale = true;
                    // 旧读数继续展示，但按错误读数的退避时长缓存，避免上游故障时反复同步请求。
                    self.lock_cache().store(&key, last.clone(), ttl);
                    return last;
                }
            }
            self.lock_cache().store(&key, quota.clone(), ttl);
            return quota;
        }
        self.last_good
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                key.clone(),
                LastGood {
                    at: Instant::now(),
                    quota: quota.clone(),
                },
            );
        let mut cache = self.lock_cache();
        cache.record_success(&key);
        cache.store(&key, quota.clone(), self.ttl);
        quota
    }

    fn lock_cache(&self) -> MutexGuard<'_, QuotaCache> {
        self.cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// 供应商配置变更后丢弃它的读数缓存，让下一次列表查询重新读取上游。
    pub(crate) fn invalidate_provider(&self, provider_id: &str) {
        // 只丢弃新鲜度缓存；last_good 保留，供上游暂时失败时继续展示旧读数。
        self.lock_cache().drop_provider(provider_id);
    }

    fn last_good(&self, key: &CacheKey) -> Option<ProviderQuota> {
        let mut last_good = self
            .last_good
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = last_good.get(key)?;
        if entry.at.elapsed() > LAST_GOOD_TTL {
            last_good.remove(key);
            return None;
        }
        Some(entry.quota.clone())
    }
}

impl QuotaCache {
    fn get(&mut self, key: &CacheKey) -> Option<ProviderQuota> {
        let entry = self.entries.get(key)?;
        if entry.inserted_at.elapsed() > entry.ttl {
            self.entries.remove(key);
            return None;
        }
        Some(entry.quota.clone())
    }

    fn store(&mut self, key: &CacheKey, quota: ProviderQuota, ttl: Duration) {
        self.entries.insert(
            key.clone(),
            CacheEntry {
                inserted_at: Instant::now(),
                ttl,
                quota,
            },
        );
    }

    fn record_failure(&mut self, key: &CacheKey) -> Duration {
        let streak = self.failures.entry(key.clone()).or_insert(0);
        *streak = streak.saturating_add(1);
        error_cache_ttl(*streak)
    }

    fn record_success(&mut self, key: &CacheKey) {
        self.failures.remove(key);
    }

    fn drop_provider(&mut self, provider_id: &str) {
        self.entries.retain(|key, _| key.provider_id != provider_id);
        self.failures
            .retain(|key, _| key.provider_id != provider_id);
    }
}

fn error_cache_ttl(streak: u32) -> Duration {
    let step = (streak.saturating_sub(1) as usize).min(ERROR_BACKOFF.len() - 1);
    ERROR_BACKOFF[step]
}

fn cache_key(provider_id: &str, base_url: &str, url: &str, api_key: &str) -> CacheKey {
    let digest = Sha256::digest(api_key.as_bytes());
    CacheKey {
        provider_id: provider_id.to_string(),
        base_url: base_url.to_string(),
        url: url.to_string(),
        key_digest: base64::engine::general_purpose::STANDARD.encode(digest),
    }
}

fn quota_with_error(code: QuotaErrorCode, message: impl Into<String>) -> ProviderQuota {
    ProviderQuota {
        plan: None,
        windows: Vec::new(),
        balance: None,
        error: Some(QuotaError {
            code,
            message: message.into(),
        }),
        read_at: None,
        stale: false,
    }
}

fn always_full_quota() -> ProviderQuota {
    ProviderQuota {
        plan: None,
        windows: vec![QuotaWindow {
            kind: QuotaWindowKind::Custom,
            span_secs: None,
            used_percent: 0.0,
            resets_at: None,
            remaining: None,
            limit: None,
            unit: None,
            display: None,
        }],
        balance: None,
        error: None,
        read_at: Some(Utc::now().to_rfc3339()),
        stale: false,
    }
}

pub(crate) fn quota_error(code: QuotaErrorCode, message: impl Into<String>) -> QuotaError {
    QuotaError {
        code,
        message: message.into(),
    }
}

pub(crate) fn http_quota_error(vendor: &str, status: reqwest::StatusCode) -> QuotaError {
    let code = match status.as_u16() {
        401 | 403 => QuotaErrorCode::Unauthorized,
        500..=599 => QuotaErrorCode::Unreachable,
        _ => QuotaErrorCode::InvalidResponse,
    };
    quota_error(
        code,
        format!("{vendor} 额度接口返回 HTTP {}", status.as_u16()),
    )
}

pub(crate) fn resolve_quota_url(base_url: &str, url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        return url.to_string();
    }
    reqwest::Url::parse(base_url)
        .ok()
        .and_then(|base| base.join(url).ok())
        .map(|resolved| resolved.to_string())
        .unwrap_or_else(|| url.to_string())
}

pub(crate) fn parse_epoch_millis(value: i64) -> Option<String> {
    if value <= 0 {
        return None;
    }
    chrono::DateTime::from_timestamp_millis(value).map(|time| time.to_rfc3339())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod structure_tests {
    #[test]
    fn quota_adapters_live_under_adapter_module() {
        assert!(std::path::Path::new("src/service/quota/adapter/glm.rs").exists());
        assert!(std::path::Path::new("src/service/quota/shared.rs").exists());
        assert!(!std::path::Path::new("src/service/quota/glm.rs").exists());
    }
}
