use super::*;
use prelay_protocol::ShareQuotaAccumulate;

#[test]
fn parses_the_rule_object() {
    let rule = parse_share_quota(r#"{"amount":1000,"accumulate":"month"}"#).expect("rule");
    assert_eq!(rule.amount, 1000);
    assert_eq!(rule.accumulate, ShareQuotaAccumulate::Month);
}

#[test]
fn folds_legacy_day_and_week_windows_into_weekly_accumulation() {
    let legacy = r#"[
        {"window":"day","limit":1000,"accumulate":true,"reset_time":"00:00"},
        {"window":"week","limit":7000,"accumulate":false,"reset_time":"00:00","reset_weekday":1}
    ]"#;
    let rule = parse_share_quota(legacy).expect("legacy rule");
    assert_eq!(rule.amount, 1000);
    assert_eq!(rule.accumulate, ShareQuotaAccumulate::Week);
}

#[test]
fn folds_legacy_day_only_rules_by_their_accumulate_flag() {
    let plain =
        parse_share_quota(r#"[{"window":"day","limit":500,"accumulate":false}]"#).expect("rule");
    assert_eq!(plain.amount, 500);
    assert_eq!(plain.accumulate, ShareQuotaAccumulate::None);

    let carried =
        parse_share_quota(r#"[{"window":"day","limit":500,"accumulate":true}]"#).expect("rule");
    assert_eq!(carried.amount, 500);
    assert_eq!(carried.accumulate, ShareQuotaAccumulate::Week);
}

#[test]
fn keeps_non_accumulating_legacy_shares_that_carry_a_week_total() {
    let legacy = r#"[
        {"window":"day","limit":100000000,"accumulate":false,"reset_time":"00:00"},
        {"window":"week","limit":700000000,"accumulate":false,"reset_time":"00:00","reset_weekday":1}
    ]"#;
    let rule = parse_share_quota(legacy).expect("legacy rule");
    assert_eq!(rule.amount, 100_000_000);
    assert_eq!(rule.accumulate, ShareQuotaAccumulate::None);
}

#[test]
fn rejects_legacy_totals_below_the_daily_derivation() {
    let tight_week = r#"[
        {"window":"day","limit":1000,"accumulate":true},
        {"window":"week","limit":3000,"accumulate":false}
    ]"#;
    assert!(parse_share_quota(tight_week).is_err());

    let tight_month = r#"[
        {"window":"day","limit":1000,"accumulate":true},
        {"window":"month","limit":10000,"accumulate":false}
    ]"#;
    assert!(parse_share_quota(tight_month).is_err());
}

#[test]
fn derives_the_daily_amount_from_a_period_only_rule() {
    let month =
        parse_share_quota(r#"[{"window":"month","limit":3000,"accumulate":false}]"#).expect("rule");
    assert_eq!(month.amount, 100);
    assert_eq!(month.accumulate, ShareQuotaAccumulate::Month);
}

#[test]
fn rejects_rules_without_a_positive_amount() {
    assert!(parse_share_quota(r#"{"amount":0,"accumulate":"none"}"#).is_err());
    assert!(parse_share_quota(r#"[{"window":"day","limit":0,"accumulate":false}]"#).is_err());
}
