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

pub(crate) struct CandidateAdmission {
    pub(crate) reservation: ReservationGuard,
    pub(crate) output_tokens_per_second: Option<u32>,
}

impl CandidateAdmission {
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self {
            reservation: ReservationGuard::none(),
            output_tokens_per_second: None,
        }
    }
}

pub(crate) async fn run_endpoint_model_candidates<T, F, Fut, R, RFut>(
    candidates: Vec<ResolvedEndpointProvider>,
    failover: &FailoverRegistry,
    no_candidate_error: AppError,
    mut reserve: R,
    mut attempt: F,
) -> Result<(T, String, CandidateAdmission), AppError>
where
    F: FnMut(ResolvedEndpointProvider, Option<u32>) -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
    R: FnMut(&ResolvedEndpointProvider) -> RFut,
    RFut: Future<Output = Result<CandidateAdmission, AppError>>,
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
) -> Result<(T, String, CandidateAdmission), AppError>
where
    F: FnMut(ResolvedEndpointProvider, Option<u32>) -> Fut,
    Fut: Future<Output = Result<T, AppError>>,
    R: FnMut(&ResolvedEndpointProvider) -> RFut,
    RFut: Future<Output = Result<CandidateAdmission, AppError>>,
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
        let admission = match timeout_at(deadline, reserve(&resolved)).await {
            Ok(Ok(admission)) => admission,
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
        let result = match timeout_at(
            deadline,
            attempt(resolved.clone(), admission.output_tokens_per_second),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => return Err(request_deadline_error(upstream_policy.request_timeout)),
        };
        match result {
            Ok(response) => {
                failover.clear(&provider_id);
                return Ok((response, provider_id, admission));
            }
            Err(error) => {
                drop(admission);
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codec::providers::spec::UpstreamProtocol;
    use crate::domain::registry::ProviderConfig;

    fn provider(id: &str) -> ResolvedEndpointProvider {
        ResolvedEndpointProvider {
            provider: ProviderConfig {
                id: id.to_string(),
                name: format!("provider {id}"),
                provider_type: "test".to_string(),
                base_url: "http://127.0.0.1:1".to_string(),
                api_key: String::new(),
                capabilities_json: None,
                models: Vec::new(),
                created_at: String::new(),
            },
            model_upstream: "test-model".to_string(),
            upstream_protocol: UpstreamProtocol::ChatCompletions,
        }
    }

    #[tokio::test]
    async fn candidate_admission_carries_output_speed() {
        let registry = FailoverRegistry::default();
        let result = run_endpoint_model_candidates(
            vec![provider("a")],
            &registry,
            AppError::BadRequest("no candidate".to_string()),
            |_| async {
                Ok::<_, AppError>(CandidateAdmission {
                    reservation: ReservationGuard::none(),
                    output_tokens_per_second: Some(240),
                })
            },
            |_candidate, output_tokens_per_second| async move {
                assert_eq!(output_tokens_per_second, Some(240));
                Ok("ok")
            },
        )
        .await
        .expect("candidate answers");

        assert_eq!(result.2.output_tokens_per_second, Some(240));
    }
}
