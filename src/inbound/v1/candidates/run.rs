use std::future::Future;
use std::time::Duration;

use tokio::time::{timeout_at, Instant};

use crate::{
    error::AppError,
    inbound::v1::endpoint_resolver::ResolvedEndpointProvider,
    outbound::client::UpstreamPolicy,
    service::{
        failover::{failure_policy, reservation_policy, FailoverRegistry, FailureClass},
        quota::ReservationGuard,
    },
};

use super::{
    lifecycle::order_candidates,
    summary::{aggregate_candidate_failures, CandidateFailure},
};

pub(crate) async fn run_endpoint_model_candidates<T, F, Fut, R, RFut>(
    candidates: Vec<ResolvedEndpointProvider>,
    failover: &FailoverRegistry,
    no_candidate_error: AppError,
    mut reserve: R,
    mut attempt: F,
) -> Result<(T, String, ReservationGuard), AppError>
where
    F: FnMut(ResolvedEndpointProvider) -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
    R: FnMut(&ResolvedEndpointProvider) -> RFut,
    RFut: Future<Output = Result<ReservationGuard, AppError>>,
{
    run_endpoint_model_candidates_with_policy(
        candidates,
        failover,
        no_candidate_error,
        &mut reserve,
        &mut attempt,
        crate::outbound::client::policy(),
    )
    .await
}

pub(crate) async fn run_endpoint_model_candidates_with_policy<T, F, Fut, R, RFut>(
    candidates: Vec<ResolvedEndpointProvider>,
    failover: &FailoverRegistry,
    no_candidate_error: AppError,
    reserve: &mut R,
    attempt: &mut F,
    upstream_policy: &UpstreamPolicy,
) -> Result<(T, String, ReservationGuard), AppError>
where
    F: FnMut(ResolvedEndpointProvider) -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
    R: FnMut(&ResolvedEndpointProvider) -> RFut,
    RFut: Future<Output = Result<ReservationGuard, AppError>>,
{
    let ordered = order_candidates(candidates, failover);
    let total_candidates = ordered.len();
    let limit = upstream_policy.max_candidates.unwrap_or(usize::MAX);
    let deadline = Instant::now()
        .checked_add(upstream_policy.request_timeout)
        .ok_or_else(|| {
            AppError::Internal(anyhow::anyhow!(
                "UPSTREAM_REQUEST_TIMEOUT_SECS is too large"
            ))
        })?;
    let mut failures = Vec::new();

    for resolved in ordered.into_iter().take(limit) {
        if Instant::now() >= deadline {
            return Err(request_deadline_error(upstream_policy.request_timeout));
        }
        let provider_id = resolved.provider.id.clone();
        let provider_name = resolved.provider.name.clone();
        let guard = match timeout_at(deadline, reserve(&resolved)).await {
            Ok(Ok(guard)) => guard,
            Ok(Err(error)) => {
                let failure = reservation_policy(&error);
                if !failure.failover {
                    return Err(error);
                }
                failures.push(CandidateFailure {
                    provider_id,
                    provider_name,
                    class: failure.class,
                    error,
                });
                continue;
            }
            Err(_) => return Err(request_deadline_error(upstream_policy.request_timeout)),
        };
        let result = match timeout_at(deadline, attempt(resolved.clone())).await {
            Ok(result) => result,
            Err(_) => return Err(request_deadline_error(upstream_policy.request_timeout)),
        };
        match result {
            Ok(response) => {
                failover.clear(&provider_id);
                return Ok((response, provider_id, guard));
            }
            Err(error) => {
                drop(guard);
                let failure = failure_policy(&error);
                if !failure.failover {
                    return Err(error);
                }
                if let Some(base) = failure.rest {
                    failover.rest(&provider_id, base);
                }
                failures.push(CandidateFailure {
                    provider_id,
                    provider_name,
                    class: failure.class,
                    error,
                });
            }
        }
    }

    if !failures.is_empty()
        && failures
            .iter()
            .all(|failure| failure.class == FailureClass::SharedQuota)
    {
        // Shared quota is identity-scoped, not a property of any provider.
        // Returning a synthesized 502 would hide the actionable 429.
        return Err(failures.remove(0).error);
    }

    match failures.len() {
        0 => Err(no_candidate_error),
        1 if total_candidates <= 1 => Err(failures.remove(0).error),
        _ => Err(aggregate_candidate_failures(
            &failures,
            total_candidates,
            limit,
        )),
    }
}

fn request_deadline_error(timeout: Duration) -> AppError {
    tracing::warn!(
        timeout_secs = timeout.as_secs(),
        "upstream candidate dispatch budget exhausted"
    );
    AppError::RequestTimeout {
        message: format!(
            "upstream candidate dispatch exceeded the request budget of {}s",
            timeout.as_secs()
        ),
    }
}
