use chrono::{DateTime, TimeZone, Utc};

pub(super) const CAMPAIGN_YEAR: i32 = 2027;

pub(super) fn within_window(now: DateTime<Utc>) -> bool {
    let Some(start) = chrono::FixedOffset::east_opt(8 * 60 * 60).and_then(|offset| {
        offset
            .with_ymd_and_hms(CAMPAIGN_YEAR - 1, 11, 28, 0, 0, 0)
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
