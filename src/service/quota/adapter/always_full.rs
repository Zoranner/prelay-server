use chrono::Utc;
use prelay_protocol::{ProviderQuota, QuotaWindow, QuotaWindowKind};

pub(super) fn fetch() -> ProviderQuota {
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
