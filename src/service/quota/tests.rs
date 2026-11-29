use std::time::{Duration, Instant};

use prelay_protocol::ProviderQuota;

use super::{cache_key, error_cache_ttl, CacheEntry, CacheKey, QuotaCache};

#[test]
fn cache_key_changes_with_the_api_key() {
    assert_ne!(
        cache_key(
            "provider",
            "https://api.example.test",
            "https://example.test",
            "key-a"
        ),
        cache_key(
            "provider",
            "https://api.example.test",
            "https://example.test",
            "key-b"
        )
    );
    assert_eq!(
        cache_key(
            "provider",
            "https://api.example.test",
            "https://example.test",
            "key-a"
        ),
        cache_key(
            "provider",
            "https://api.example.test",
            "https://example.test",
            "key-a"
        )
    );
}

#[test]
fn errors_back_off_with_consecutive_failures() {
    assert_eq!(error_cache_ttl(1), Duration::from_secs(5));
    assert_eq!(error_cache_ttl(2), Duration::from_secs(15));
    assert_eq!(error_cache_ttl(3), Duration::from_secs(30));
    assert_eq!(error_cache_ttl(4), Duration::from_secs(60));
    assert_eq!(error_cache_ttl(100), Duration::from_secs(60));
}

#[test]
fn failure_streak_survives_expiry_and_success_resets_it() {
    let mut cache = QuotaCache::default();
    let key = probe_key("provider");
    assert_eq!(cache.record_failure(&key), Duration::from_secs(5));
    cache.store(&key, quota(), Duration::from_secs(60));
    assert!(cache.get(&key).is_some());
    cache.entries.insert(
        key.clone(),
        CacheEntry {
            inserted_at: Instant::now() - Duration::from_secs(6),
            ttl: Duration::from_secs(5),
            quota: quota(),
        },
    );
    assert!(cache.get(&key).is_none());
    assert_eq!(cache.record_failure(&key), Duration::from_secs(15));
    cache.record_success(&key);
    assert_eq!(cache.record_failure(&key), Duration::from_secs(5));
}

fn probe_key(provider_id: &str) -> CacheKey {
    cache_key(
        provider_id,
        "https://api.example.test",
        "https://example.test",
        "key-a",
    )
}

fn quota() -> ProviderQuota {
    ProviderQuota {
        plan: None,
        windows: Vec::new(),
        balance: None,
        error: None,
        read_at: None,
        stale: false,
    }
}
