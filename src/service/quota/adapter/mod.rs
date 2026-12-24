use prelay_protocol::{ProviderQuota, QuotaError};

use crate::domain::catalog::{CatalogQuota, QuotaAdapterKind};

pub(super) mod always_full;
pub(super) mod commandcode;
pub(super) mod deepseek;
pub(super) mod glm;
pub(super) mod kimi;
pub(super) mod minimax;
pub(super) mod opencode;

pub(super) fn always_full_quota() -> ProviderQuota {
    always_full::fetch()
}

pub(super) async fn fetch(
    client: &reqwest::Client,
    base_url: &str,
    quota: &CatalogQuota,
    api_key: &str,
) -> Result<ProviderQuota, QuotaError> {
    match quota.adapter {
        QuotaAdapterKind::DeepSeekBalance => {
            deepseek::fetch(client, base_url, quota, api_key).await
        }
        QuotaAdapterKind::MiniMaxPlan => minimax::fetch(client, base_url, quota, api_key).await,
        QuotaAdapterKind::GlmCodingPlan => glm::fetch(client, base_url, quota, api_key).await,
        QuotaAdapterKind::KimiCodeUsages => kimi::fetch(client, base_url, quota, api_key).await,
        QuotaAdapterKind::CommandCodeCredits => {
            commandcode::fetch(client, base_url, quota, api_key).await
        }
        QuotaAdapterKind::OpenCodeGoUsage => {
            opencode::fetch(client, base_url, quota, api_key).await
        }
        QuotaAdapterKind::AlwaysFull => Ok(always_full_quota()),
    }
}
