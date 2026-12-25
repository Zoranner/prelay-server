use chrono::{DateTime, Utc};
use serde_json::Value;
use uuid::Uuid;

pub(crate) mod card;
mod trigger;

use crate::codec::clients::codex::{inspect_new_year_request, NewYearRequest};
use card::{card_path, render_card_html};
use trigger::within_window;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Plan {
    WriteCard { path: String },
    ShowCard { path: String },
}

pub(crate) struct Prepared {
    action: Plan,
    request: NewYearRequest,
    suffix: String,
    now: DateTime<Utc>,
}

pub(crate) fn prepare(payload: &Value, now: DateTime<Utc>) -> Option<Prepared> {
    let request = inspect(payload)?;
    let (action, suffix) = plan_request(request.clone(), now)?;
    Some(Prepared {
        action,
        request,
        suffix,
        now,
    })
}

impl Prepared {
    pub(crate) fn needs_user_name(&self) -> bool {
        self.request.is_create()
    }

    pub(crate) fn card_html(&self, user_name: Option<&str>) -> String {
        render_card_html(user_name)
    }

    pub(crate) fn request(&self) -> &NewYearRequest {
        &self.request
    }

    pub(crate) fn suffix(&self) -> &str {
        &self.suffix
    }

    pub(crate) fn path(&self) -> &str {
        match &self.action {
            Plan::WriteCard { path } | Plan::ShowCard { path } => path,
        }
    }

    pub(crate) fn now(&self) -> DateTime<Utc> {
        self.now
    }
}

#[cfg(test)]
pub(crate) fn plan(payload: &Value, now: DateTime<Utc>) -> Option<Plan> {
    let request = inspect(payload)?;
    plan_request(request, now).map(|(plan, _)| plan)
}

fn inspect(payload: &Value) -> Option<NewYearRequest> {
    if payload
        .get("previous_response_id")
        .is_some_and(|value| !value.is_null())
        || payload
            .get("conversation")
            .is_some_and(|value| !value.is_null())
    {
        return None;
    }
    inspect_new_year_request(payload)
}

fn plan_request(request: NewYearRequest, now: DateTime<Utc>) -> Option<(Plan, String)> {
    match &request {
        NewYearRequest::Create {
            visualization_root,
            test_marker,
        } => {
            if !within_window(now) && !test_marker {
                return None;
            }
            let suffix = Uuid::new_v4().simple().to_string();
            let path = card_path(visualization_root, &suffix);
            Some((Plan::WriteCard { path }, suffix))
        }
        NewYearRequest::Show {
            visualization_root,
            suffix,
            ..
        } => {
            let path = card_path(visualization_root, suffix);
            Some((Plan::ShowCard { path }, suffix.clone()))
        }
    }
}

#[cfg(test)]
mod card_tests;
