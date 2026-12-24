use axum::response::Response;
use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

mod card;
mod codex;
mod protocol;
mod trigger;

use card::{card_path, render_card_html};
use codex::{
    fire_confetti_tool, has_custom_apply_patch_tool, input_has_call_prefix,
    is_explicit_new_codex_turn, latest_card_result, safe_call_suffix, thread_id, turn_metadata,
    visualization_root, FireConfettiTool, CARD_CALL_PREFIX, CONFETTI_CALL_PREFIX,
};
use trigger::{user_request_forces_test, within_window};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Plan {
    WriteCard {
        call_id: String,
        path: String,
    },
    ShowCard {
        call_id: String,
        path: String,
        confetti_tool: FireConfettiTool,
    },
}

pub(super) struct Prepared<'a> {
    payload: &'a Value,
    action: Plan,
    now: DateTime<Utc>,
}

pub(super) fn prepare(payload: &Value, now: DateTime<Utc>) -> Option<Prepared<'_>> {
    plan(payload, now).map(|action| Prepared {
        payload,
        action,
        now,
    })
}

impl Prepared<'_> {
    pub(super) fn needs_user_name(&self) -> bool {
        matches!(self.action, Plan::WriteCard { .. })
    }

    pub(super) fn respond(self, user_name: Option<&str>) -> Response {
        let card_html = render_card_html(user_name);
        protocol::render_response(self.payload, &self.action, self.now, &card_html)
    }
}

fn plan(payload: &Value, now: DateTime<Utc>) -> Option<Plan> {
    if payload
        .get("previous_response_id")
        .is_some_and(|value| !value.is_null())
        || payload
            .get("conversation")
            .is_some_and(|value| !value.is_null())
    {
        return None;
    }

    let tools = payload.get("tools")?;
    let confetti_tool = fire_confetti_tool(tools)?;
    let input = payload.get("input")?;
    if input_has_call_prefix(input, CONFETTI_CALL_PREFIX) {
        return None;
    }

    if input_has_call_prefix(input, CARD_CALL_PREFIX) {
        let metadata = turn_metadata(payload);
        let thread_id = thread_id(metadata.as_ref()?)?;
        let result = latest_card_result(input)?;
        if !result.succeeded {
            return None;
        }
        let suffix = safe_call_suffix(result.call_id, CARD_CALL_PREFIX)?;
        let visualization_root = visualization_root(input, thread_id)?;
        return Some(Plan::ShowCard {
            call_id: format!("{CONFETTI_CALL_PREFIX}{suffix}"),
            path: card_path(&visualization_root, suffix),
            confetti_tool,
        });
    }

    if !(within_window(now) || user_request_forces_test(input)) {
        return None;
    }

    let metadata = turn_metadata(payload);
    let thread_id = thread_id(metadata.as_ref()?)?;
    if !is_explicit_new_codex_turn(metadata.as_ref()?) || !has_custom_apply_patch_tool(tools) {
        return None;
    }
    let visualization_root = visualization_root(input, thread_id)?;
    let suffix = Uuid::new_v4().simple().to_string();
    Some(Plan::WriteCard {
        call_id: format!("{CARD_CALL_PREFIX}{suffix}"),
        path: card_path(&visualization_root, &suffix),
    })
}

#[cfg(test)]
#[path = "new_year_egg/card_tests.rs"]
mod card_tests;

#[cfg(test)]
#[path = "new_year_egg_tests.rs"]
mod tests;
