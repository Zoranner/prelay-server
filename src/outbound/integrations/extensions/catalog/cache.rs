use std::{
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

use tokio::sync::{Mutex, MutexGuard, RwLock};

use super::CatalogEntry;

/// 失败重试的起始间隔；实际间隔按连续失败次数指数增长。
const RETRY_BASE: Duration = Duration::from_secs(5);
/// 失败重试的最大间隔，避免上游恢复后仍长时间拒绝刷新。
const RETRY_CAP: Duration = Duration::from_secs(60);

/// 扩展目录缓存：快照、刷新闸门、后台重验证名额和失败退避的唯一所有者。
///
/// 快照使用独立的读写锁，热缓存读取不会被正在进行的扫描阻塞；
/// 刷新闸门串行化所有扫描并记录退避状态，避免并发请求各自重扫上游。
pub(super) struct CatalogCache {
    ttl: Duration,
    snapshot: RwLock<Option<Snapshot>>,
    gate: Mutex<RefreshGate>,
    revalidating: Arc<AtomicBool>,
}

struct Snapshot {
    loaded_at: Instant,
    entries: Vec<CatalogEntry>,
}

#[derive(Default)]
struct RefreshGate {
    consecutive_failures: u32,
    retry_after: Option<Instant>,
    reused_refreshes: u64,
}

/// 一次缓存读取的可见结果。
pub(super) enum Lookup {
    Fresh {
        entries: Vec<CatalogEntry>,
        age: Duration,
    },
    Stale {
        entries: Vec<CatalogEntry>,
        age: Duration,
    },
    Empty,
}

/// 冷缓存请求在刷新闸门后的去向。
pub(super) enum Begin<'a> {
    /// 等待期间缓存已被其他请求填好，直接复用。
    Reuse {
        entries: Vec<CatalogEntry>,
        waited: Duration,
        reused_total: u64,
    },
    /// 上一次扫描失败后的退避窗口内，不再触碰上游。
    Backoff {
        retry_in: Duration,
        consecutive_failures: u32,
    },
    /// 由当前请求负责本次扫描。
    Lead(RefreshLead<'a>),
}

/// 负责一次扫描的闸门持有者；结束时必须发布快照或记录失败。
pub(super) struct RefreshLead<'a> {
    cache: &'a CatalogCache,
    gate: MutexGuard<'a, RefreshGate>,
}

/// 一次失败后的退避结果，供调用方记录日志。
pub(super) struct RefreshBackoff {
    pub retry_in: Duration,
    pub consecutive_failures: u32,
}

/// 后台重验证任务的占位；任务结束或 panic 时释放，避免标志永久为真。
pub(super) struct RevalidationGuard {
    flag: Arc<AtomicBool>,
}

impl Drop for RevalidationGuard {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
    }
}

impl CatalogCache {
    pub(super) fn new(ttl: Duration) -> Self {
        Self {
            ttl,
            snapshot: RwLock::new(None),
            gate: Mutex::new(RefreshGate::default()),
            revalidating: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn ttl(&self) -> Duration {
        self.ttl
    }

    pub(super) async fn lookup(&self) -> Lookup {
        let snapshot = self.snapshot.read().await;
        match snapshot.as_ref() {
            None => Lookup::Empty,
            Some(snapshot) => {
                let age = snapshot.loaded_at.elapsed();
                if age < self.ttl {
                    Lookup::Fresh {
                        entries: snapshot.entries.clone(),
                        age,
                    }
                } else {
                    Lookup::Stale {
                        entries: snapshot.entries.clone(),
                        age,
                    }
                }
            }
        }
    }

    /// 冷缓存路径：拿到闸门后复查快照与退避，避免并发请求各自扫描。
    pub(super) async fn begin(&self) -> Begin<'_> {
        let started = Instant::now();
        let mut gate = self.gate.lock().await;
        if let Some(entries) = self.fresh_entries().await {
            gate.reused_refreshes = gate.reused_refreshes.saturating_add(1);
            return Begin::Reuse {
                entries,
                waited: started.elapsed(),
                reused_total: gate.reused_refreshes,
            };
        }
        if let Some(retry_after) = gate
            .retry_after
            .filter(|retry_after| *retry_after > started)
        {
            return Begin::Backoff {
                retry_in: retry_after - started,
                consecutive_failures: gate.consecutive_failures,
            };
        }
        Begin::Lead(RefreshLead { cache: self, gate })
    }

    /// 过期路径：仅在没有进行中的刷新且不在退避窗口内时占用后台重验证名额。
    pub(super) fn begin_revalidation(&self) -> Option<RevalidationGuard> {
        if self.revalidating.swap(true, Ordering::AcqRel) {
            return None;
        }
        let guard = RevalidationGuard {
            flag: self.revalidating.clone(),
        };
        let gate = self.gate.try_lock().ok()?;
        if gate
            .retry_after
            .is_some_and(|retry_after| retry_after > Instant::now())
        {
            return None;
        }
        Some(guard)
    }

    async fn fresh_entries(&self) -> Option<Vec<CatalogEntry>> {
        let snapshot = self.snapshot.read().await;
        snapshot
            .as_ref()
            .filter(|snapshot| snapshot.loaded_at.elapsed() < self.ttl)
            .map(|snapshot| snapshot.entries.clone())
    }
}

impl RefreshLead<'_> {
    /// 发布新快照并清空退避，返回上一份快照供调用方对比策略变化。
    pub(super) async fn publish(mut self, entries: Vec<CatalogEntry>) -> Vec<CatalogEntry> {
        let mut snapshot = self.cache.snapshot.write().await;
        let previous = snapshot
            .take()
            .map(|snapshot| snapshot.entries)
            .unwrap_or_default();
        *snapshot = Some(Snapshot {
            loaded_at: Instant::now(),
            entries,
        });
        self.gate.consecutive_failures = 0;
        self.gate.retry_after = None;
        previous
    }

    /// 记录一次扫描失败，并按连续失败次数计算退避窗口。
    pub(super) fn fail(mut self) -> RefreshBackoff {
        self.gate.consecutive_failures = self.gate.consecutive_failures.saturating_add(1);
        let retry_in = retry_delay(self.cache.ttl, self.gate.consecutive_failures);
        self.gate.retry_after = Some(Instant::now() + retry_in);
        RefreshBackoff {
            retry_in,
            consecutive_failures: self.gate.consecutive_failures,
        }
    }
}

/// 退避间隔从 5s 起指数增长，最多 60s，并且不超过缓存 TTL。
fn retry_delay(ttl: Duration, consecutive_failures: u32) -> Duration {
    let exponent = consecutive_failures.saturating_sub(1).min(6);
    let scaled = RETRY_BASE.saturating_mul(1u32 << exponent);
    scaled.min(RETRY_CAP).min(ttl)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::retry_delay;

    #[test]
    fn retry_delay_grows_exponentially_and_stops_at_the_ceiling() {
        let ttl = Duration::from_secs(300);
        assert_eq!(retry_delay(ttl, 1), Duration::from_secs(5));
        assert_eq!(retry_delay(ttl, 2), Duration::from_secs(10));
        assert_eq!(retry_delay(ttl, 4), Duration::from_secs(40));
        assert_eq!(retry_delay(ttl, 5), Duration::from_secs(60));
        assert_eq!(retry_delay(ttl, 30), Duration::from_secs(60));
    }

    #[test]
    fn retry_delay_never_exceeds_the_cache_ttl() {
        assert_eq!(
            retry_delay(Duration::from_secs(1), 1),
            Duration::from_secs(1)
        );
        assert_eq!(
            retry_delay(Duration::from_secs(3), 4),
            Duration::from_secs(3)
        );
    }
}
