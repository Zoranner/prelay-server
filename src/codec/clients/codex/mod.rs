use chrono::{DateTime, Utc};
use serde_json::Value;

mod new_year_records;
mod request;
mod response;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum NewYearRequest {
    Create {
        visualization_root: String,
        test_marker: bool,
    },
    Show {
        visualization_root: String,
        suffix: String,
        continuation: CardContinuation,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CardContinuation {
    confetti_tool: request::FireConfettiTool,
}

impl NewYearRequest {
    pub(crate) fn is_create(&self) -> bool {
        matches!(self, Self::Create { .. })
    }
}

pub(crate) struct RenderedNewYear {
    pub(crate) completion: Value,
    pub(crate) stream_body: String,
    pub(crate) output_items: Vec<Value>,
}

pub(crate) fn inspect_new_year_request(payload: &Value) -> Option<NewYearRequest> {
    request::inspect(payload)
}

pub(crate) fn strip_new_year_presentation_records(items: &[Value]) -> Vec<Value> {
    new_year_records::strip_presentation_records(items)
}

pub(crate) fn render_new_year_response(
    request: &NewYearRequest,
    suffix: &str,
    path: &str,
    card_html: &str,
    now: DateTime<Utc>,
    response_id: &str,
    model: &str,
) -> RenderedNewYear {
    response::render(request, suffix, path, card_html, now, response_id, model)
}
