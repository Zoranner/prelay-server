use std::time::Duration;

use prelay_server::outbound::client::UpstreamPolicy;

#[test]
fn uses_safe_defaults_when_optional_environment_variables_are_missing() {
    let policy = UpstreamPolicy::from_values(None, None, None, None, None).expect("default policy");

    assert_eq!(policy.connect_timeout, Duration::from_secs(10));
    assert_eq!(policy.read_timeout, Duration::from_secs(300));
    assert_eq!(policy.request_timeout, Duration::from_secs(900));
    assert_eq!(policy.max_retries, 0);
    assert_eq!(policy.retry_backoff, Duration::from_millis(250));
    assert_eq!(policy.max_candidates, None);
}

#[test]
fn parses_global_upstream_policy_values() {
    let policy = UpstreamPolicy::from_values_with_request_timeout(
        Some("5"),
        Some("45"),
        Some("120"),
        Some("2"),
        Some("500"),
        Some("3"),
    )
    .expect("valid policy");

    assert_eq!(policy.connect_timeout, Duration::from_secs(5));
    assert_eq!(policy.read_timeout, Duration::from_secs(45));
    assert_eq!(policy.request_timeout, Duration::from_secs(120));
    assert_eq!(policy.max_retries, 2);
    assert_eq!(policy.retry_backoff, Duration::from_millis(500));
    assert_eq!(policy.max_candidates, Some(3));
}

#[test]
fn rejects_zero_timeouts_and_candidate_limit() {
    assert!(UpstreamPolicy::from_values(Some("0"), None, None, None, None).is_err());
    assert!(UpstreamPolicy::from_values(None, Some("0"), None, None, None).is_err());
    assert!(UpstreamPolicy::from_values_with_request_timeout(
        None,
        None,
        Some("0"),
        None,
        None,
        None
    )
    .is_err());
    assert!(UpstreamPolicy::from_values(None, None, None, None, Some("0")).is_err());
}

#[test]
fn rejects_a_request_timeout_that_cannot_be_added_to_an_instant() {
    assert!(UpstreamPolicy::from_values_with_request_timeout(
        None,
        None,
        Some("18446744073709551615"),
        None,
        None,
        None
    )
    .is_err());
}
