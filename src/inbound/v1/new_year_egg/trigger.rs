use chrono::{DateTime, TimeZone, Utc};
use serde_json::Value;

use super::codex::text_part;

pub(super) const TEST_MARKER: &str = "<!-- PRELAY_NEW_YEAR_EGG -->";
pub(super) const CAMPAIGN_YEAR: i32 = 2027;

pub(super) fn within_window(now: DateTime<Utc>) -> bool {
    let Some(start) = chrono::FixedOffset::east_opt(8 * 60 * 60).and_then(|offset| {
        offset
            .with_ymd_and_hms(CAMPAIGN_YEAR, 1, 1, 0, 0, 0)
            .single()
    }) else {
        return false;
    };
    let Some(end) = chrono::FixedOffset::east_opt(8 * 60 * 60).and_then(|offset| {
        offset
            .with_ymd_and_hms(CAMPAIGN_YEAR, 1, 4, 0, 0, 0)
            .single()
    }) else {
        return false;
    };
    now >= start.with_timezone(&Utc) && now < end.with_timezone(&Utc)
}

pub(super) fn user_request_forces_test(input: &Value) -> bool {
    input.as_array().is_some_and(|items| {
        items.iter().rev().any(|item| {
            item.get("role").and_then(Value::as_str) == Some("user")
                && item
                    .get("content")
                    .is_some_and(|content| content_contains_marker(content, TEST_MARKER))
        })
    })
}

fn content_contains_marker(content: &Value, marker: &str) -> bool {
    match content {
        Value::String(text) => text.contains(marker),
        Value::Array(parts) => parts
            .iter()
            .filter_map(text_part)
            .any(|text| text.contains(marker)),
        _ => false,
    }
}
