use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::http::StatusCode;

use crate::error::AppError;

/// 连续失败后的冷却上限：十分钟。
const MAX_REST: Duration = Duration::from_secs(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureClass {
    /// 连接失败、超时、限流或上游 5xx；可以换候选并短暂休息。
    Transport,
    /// 请求形态或方言不被该候选接受；可以换候选，但不能归因于 Provider 健康。
    CandidateRejected,
    /// 候选凭据或权限无效；可以换候选并休息。
    CandidateAuth,
    /// 候选余额或套餐额度不足；可以换候选并休息。
    CandidateQuota,
    /// 候选的模型或路由不存在；可以换候选，但不休息。
    CandidateRoute,
    /// 上游返回了无法解析的成功响应。
    InvalidResponse,
    /// 当前身份在共享额度窗口内已耗尽；只影响该身份的候选决策。
    SharedQuota,
    /// 本地校验、录制或基础设施错误；不能转成 Provider 健康问题。
    Local,
}

impl FailureClass {
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Transport => "transport",
            Self::CandidateRejected => "candidate_rejected",
            Self::CandidateAuth => "candidate_auth",
            Self::CandidateQuota => "candidate_quota",
            Self::CandidateRoute => "candidate_route",
            Self::InvalidResponse => "invalid_response",
            Self::SharedQuota => "shared_quota",
            Self::Local => "local",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FailurePolicy {
    /// Whether another request may be made to the same candidate after the
    /// backoff. Dialect and request-shape failures must not be replayed here.
    pub(crate) retry_same_candidate: bool,
    pub(crate) failover: bool,
    pub(crate) rest: Option<Duration>,
    pub(crate) class: FailureClass,
}

/// 尝试失败后的唯一策略入口。候选循环不再自行判断某个错误是否可转移，
/// 也不再把请求形态、额度或基础设施错误写成 Provider 健康状态。
pub(crate) fn failure_policy(error: &AppError) -> FailurePolicy {
    match error {
        // 连接失败、连接超时或读取超时：无法建立到上游的可靠连接。
        AppError::Upstream { status: None, .. } => FailurePolicy {
            retry_same_candidate: true,
            failover: true,
            rest: Some(Duration::from_secs(60)),
            class: FailureClass::Transport,
        },
        AppError::Upstream {
            status: Some(status),
            ..
        } => upstream_status_policy(*status),
        // 上游返回了无法解析的响应（例如网页或空体）：按上游故障冷却。
        AppError::UpstreamInvalidResponse { .. } => FailurePolicy {
            retry_same_candidate: false,
            failover: true,
            rest: Some(Duration::from_secs(60)),
            class: FailureClass::InvalidResponse,
        },
        _ => FailurePolicy {
            retry_same_candidate: false,
            failover: false,
            rest: None,
            class: FailureClass::Local,
        },
    }
}

pub(crate) fn upstream_status_policy(status: StatusCode) -> FailurePolicy {
    match status.as_u16() {
        // 请求形态或方言被该候选拒绝：可以继续尝试其他候选，但不休息。
        400 | 422 => FailurePolicy {
            retry_same_candidate: false,
            failover: true,
            rest: None,
            class: FailureClass::CandidateRejected,
        },
        // 凭据无效、欠费或权限问题：冷却更久，避免每个请求都白撞。
        401..=403 => FailurePolicy {
            retry_same_candidate: false,
            failover: true,
            rest: Some(Duration::from_secs(300)),
            class: if status.as_u16() == 402 {
                FailureClass::CandidateQuota
            } else {
                FailureClass::CandidateAuth
            },
        },
        // 模型或路由不存在：可能是接入点映射短暂失配，换候选但不休息。
        404 => FailurePolicy {
            retry_same_candidate: false,
            failover: true,
            rest: None,
            class: FailureClass::CandidateRoute,
        },
        // 限流、请求超时与上游故障：短暂冷却后重试。
        408 | 429 | 500..=599 => FailurePolicy {
            retry_same_candidate: true,
            failover: true,
            rest: Some(Duration::from_secs(60)),
            class: FailureClass::Transport,
        },
        // 其余 4xx 仍是该候选拒绝当前请求，不归因于 Provider 健康。
        400..=499 => FailurePolicy {
            retry_same_candidate: false,
            failover: true,
            rest: None,
            class: FailureClass::CandidateRejected,
        },
        _ => FailurePolicy {
            retry_same_candidate: false,
            failover: false,
            rest: None,
            class: FailureClass::Local,
        },
    }
}

/// 额度预留失败的策略。共享额度耗尽只影响当前身份，不能把 Provider 写进
/// 全局休息表；数据库、录制或本地校验错误必须直接终止。
pub(crate) fn reservation_policy(error: &AppError) -> FailurePolicy {
    match error {
        AppError::OpenAi { status, .. } if *status == StatusCode::TOO_MANY_REQUESTS => {
            FailurePolicy {
                retry_same_candidate: false,
                failover: true,
                rest: None,
                class: FailureClass::SharedQuota,
            }
        }
        _ => FailurePolicy {
            retry_same_candidate: false,
            failover: false,
            rest: None,
            class: FailureClass::Local,
        },
    }
}

/// 进程内的失败冷却表：provider_config id -> 冷却截止时间。
///
/// 一次请求的某个候选失败后按失败类别冷却一段时间；冷却中的候选在排序时
/// 排到最后但不会被丢弃，冷却到期自动恢复。成功响应会清除该供应商的冷却。
#[derive(Clone, Debug, Default)]
pub struct FailoverRegistry {
    rests: Arc<Mutex<HashMap<String, RestEntry>>>,
}

#[derive(Clone, Copy, Debug)]
struct RestEntry {
    /// 冷却截止时间；到达后该供应商恢复。
    until: Instant,
    /// 本轮连续失败次数，用于退避。
    consecutive: u32,
}

impl FailoverRegistry {
    /// 记录一次失败并返回本次冷却时长；连续失败按倍率退避，上限 `MAX_REST`。
    pub fn rest(&self, provider_id: &str, base: Duration) -> Duration {
        let mut rests = self.lock();
        let now = Instant::now();
        let consecutive = match rests.get(provider_id) {
            Some(entry) if entry.until > now => entry.consecutive.saturating_add(1),
            _ => 1,
        };
        let shift = consecutive.saturating_sub(1).min(10);
        let duration = base.saturating_mul(1u32 << shift).min(MAX_REST);
        rests.insert(
            provider_id.to_string(),
            RestEntry {
                until: now + duration,
                consecutive,
            },
        );
        duration
    }

    /// 供应商成功响应后清除它的冷却记录。
    pub fn clear(&self, provider_id: &str) {
        self.lock().remove(provider_id);
    }

    /// 该供应商是否仍在冷却中；冷却到期自动失效。
    pub fn resting(&self, provider_id: &str) -> bool {
        let mut rests = self.lock();
        match rests.get(provider_id) {
            Some(entry) if entry.until > Instant::now() => true,
            Some(_) => {
                rests.remove(provider_id);
                false
            }
            None => false,
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, RestEntry>> {
        self.rests
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::{failure_policy, reservation_policy, FailoverRegistry, FailureClass, MAX_REST};
    use crate::error::AppError;
    use axum::http::StatusCode;
    use std::time::Duration;

    fn upstream(status: Option<u16>) -> AppError {
        AppError::Upstream {
            status: status.map(|code| StatusCode::from_u16(code).expect("valid status")),
            message: String::new(),
        }
    }

    #[test]
    fn failure_policy_covers_failure_kinds() {
        let transport = failure_policy(&upstream(None));
        assert!(transport.retry_same_candidate);
        assert!(transport.failover);
        assert_eq!(transport.rest, Some(Duration::from_secs(60)));
        assert_eq!(transport.class, FailureClass::Transport);

        let server = failure_policy(&upstream(Some(502)));
        assert!(server.retry_same_candidate);
        assert!(server.failover);
        assert_eq!(server.rest, Some(Duration::from_secs(60)));
        assert_eq!(server.class, FailureClass::Transport);

        let rate_limit = failure_policy(&upstream(Some(429)));
        assert!(rate_limit.retry_same_candidate);
        assert!(rate_limit.failover);
        assert_eq!(rate_limit.rest, Some(Duration::from_secs(60)));
        assert_eq!(rate_limit.class, FailureClass::Transport);

        for status in [401, 403] {
            let auth = failure_policy(&upstream(Some(status)));
            assert!(!auth.retry_same_candidate);
            assert!(auth.failover);
            assert_eq!(auth.rest, Some(Duration::from_secs(300)));
            assert_eq!(auth.class, FailureClass::CandidateAuth);
        }

        let quota = failure_policy(&upstream(Some(402)));
        assert!(!quota.retry_same_candidate);
        assert!(quota.failover);
        assert_eq!(quota.rest, Some(Duration::from_secs(300)));
        assert_eq!(quota.class, FailureClass::CandidateQuota);

        for status in [400, 422, 405] {
            let rejected = failure_policy(&upstream(Some(status)));
            assert!(!rejected.retry_same_candidate);
            assert!(rejected.failover);
            assert_eq!(rejected.rest, None);
            assert_eq!(rejected.class, FailureClass::CandidateRejected);
        }

        let route = failure_policy(&upstream(Some(404)));
        assert!(!route.retry_same_candidate);
        assert!(route.failover);
        assert_eq!(route.rest, None);
        assert_eq!(route.class, FailureClass::CandidateRoute);

        let invalid = failure_policy(&AppError::UpstreamInvalidResponse {
            message: String::new(),
        });
        assert!(!invalid.retry_same_candidate);
        assert!(invalid.failover);
        assert_eq!(invalid.rest, Some(Duration::from_secs(60)));
        assert_eq!(invalid.class, FailureClass::InvalidResponse);

        let local = failure_policy(&AppError::BadRequest(String::new()));
        assert!(!local.retry_same_candidate);
        assert!(!local.failover);
        assert_eq!(local.rest, None);
        assert_eq!(local.class, FailureClass::Local);
    }

    #[test]
    fn reservation_policy_separates_quota_from_local_failures() {
        let quota = reservation_policy(&AppError::OpenAi {
            status: StatusCode::TOO_MANY_REQUESTS,
            error_type: "insufficient_quota",
            code: "shared_quota_exhausted",
            param: None,
            message: "shared quota exhausted".to_string(),
        });
        assert!(!quota.retry_same_candidate);
        assert!(quota.failover);
        assert_eq!(quota.rest, None);
        assert_eq!(quota.class, FailureClass::SharedQuota);

        let local = reservation_policy(&AppError::Internal(anyhow::anyhow!("database down")));
        assert!(!local.retry_same_candidate);
        assert!(!local.failover);
        assert_eq!(local.rest, None);
        assert_eq!(local.class, FailureClass::Local);
    }

    #[test]
    fn rest_expires() {
        let registry = FailoverRegistry::default();
        assert!(!registry.resting("p1"));
        registry.rest("p1", Duration::from_millis(40));
        assert!(registry.resting("p1"));
        std::thread::sleep(Duration::from_millis(60));
        assert!(!registry.resting("p1"));
    }

    #[test]
    fn consecutive_failures_back_off_and_cap() {
        let registry = FailoverRegistry::default();
        let first = registry.rest("p1", Duration::from_millis(50));
        let second = registry.rest("p1", Duration::from_millis(50));
        let third = registry.rest("p1", Duration::from_millis(50));
        assert_eq!(first, Duration::from_millis(50));
        assert_eq!(second, Duration::from_millis(100));
        assert_eq!(third, Duration::from_millis(200));

        let capped = registry.rest("p2", Duration::from_secs(600));
        assert_eq!(capped, MAX_REST);
        let capped_again = registry.rest("p2", Duration::from_secs(600));
        assert_eq!(capped_again, MAX_REST);
    }

    #[test]
    fn clear_forgets_rest() {
        let registry = FailoverRegistry::default();
        registry.rest("p1", Duration::from_millis(500));
        assert!(registry.resting("p1"));
        registry.clear("p1");
        assert!(!registry.resting("p1"));
    }
}
