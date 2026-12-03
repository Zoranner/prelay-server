use axum::{body::Body, response::Response};
use futures::StreamExt;

use crate::{
    inbound::v1::endpoint_resolver::ResolvedEndpointProvider,
    service::{failover::FailoverRegistry, quota::ReservationGuard},
};

/// 把预留绑定到响应体生命周期，流式响应结束或断开后才释放。
pub(crate) fn hold_reservation(
    response: Response,
    mut guard: ReservationGuard,
    settle_pending: bool,
) -> Response {
    guard.set_settle_on_drop(settle_pending && response.status().is_success());
    let (parts, body) = response.into_parts();
    let body = Body::from_stream(body.into_data_stream().map(move |chunk| {
        let _held = &guard;
        chunk
    }));
    Response::from_parts(parts, body)
}

/// 冷却中的候选排到最后（各自保持原有相对顺序），但不会被丢弃。
pub(super) fn order_candidates(
    candidates: Vec<ResolvedEndpointProvider>,
    failover: &FailoverRegistry,
) -> Vec<ResolvedEndpointProvider> {
    let (resting, ready): (Vec<_>, Vec<_>) = candidates
        .into_iter()
        .partition(|candidate| failover.resting(&candidate.provider.id));
    ready.into_iter().chain(resting).collect()
}
