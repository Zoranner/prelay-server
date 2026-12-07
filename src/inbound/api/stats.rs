use axum::{
    extract::{Extension, State},
    routing::get,
    Json, Router,
};
use prelay_protocol::{
    stats::{LeaderboardMetric, UserLeaderboardEntry},
    ActivitySummary, ModelStatsSummary, ProviderStatsSummary, StatsOverview,
    TokenUsageTimelinePoint,
};
use serde::Deserialize;

use crate::{
    domain::stats::{ModelStatsScope, StatsRange},
    AppState,
};

use super::auth::CurrentIdentity;
use super::{ApiError, ApiQuery};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/stats/overview", get(overview))
        .route("/stats/timeline", get(timeline))
        .route("/stats/activities", get(activities))
        .route("/stats/models", get(models))
        .route("/stats/providers", get(providers))
        .route("/stats/leaderboard", get(leaderboard))
}

#[derive(Deserialize)]
struct StatsQuery {
    range: Option<StatsRange>,
    scope: Option<ModelStatsScope>,
}

impl StatsQuery {
    fn range(&self) -> StatsRange {
        self.range.unwrap_or_default()
    }

    fn scope(&self) -> ModelStatsScope {
        self.scope.unwrap_or_default()
    }
}

#[derive(Deserialize)]
struct ModelStatsQuery {
    range: Option<StatsRange>,
    scope: Option<ModelStatsScope>,
}

impl ModelStatsQuery {
    fn range(&self) -> StatsRange {
        self.range.unwrap_or_default()
    }

    fn scope(&self) -> ModelStatsScope {
        self.scope.unwrap_or_default()
    }
}

/// 目前只放开按天粒度：其余粒度仍按 range 的默认映射，其它取值按非法参数拒绝。
#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum TimelineGranularityParam {
    Day,
}

#[derive(Deserialize)]
struct TimelineQuery {
    range: Option<StatsRange>,
    granularity: Option<TimelineGranularityParam>,
    scope: Option<ModelStatsScope>,
}

impl TimelineQuery {
    fn range(&self) -> StatsRange {
        self.range.unwrap_or_default()
    }

    fn scope(&self) -> ModelStatsScope {
        self.scope.unwrap_or_default()
    }
}

async fn timeline(
    State(state): State<AppState>,
    Extension(identity): Extension<CurrentIdentity>,
    ApiQuery(query): ApiQuery<TimelineQuery>,
) -> Result<Json<Vec<TokenUsageTimelinePoint>>, ApiError> {
    let points = match query.granularity {
        Some(TimelineGranularityParam::Day) => {
            state
                .storage
                .daily_token_usage_timeline(&identity.id, query.scope(), query.range())
                .await?
        }
        None => {
            state
                .storage
                .token_usage_timeline(&identity.id, query.scope(), query.range())
                .await?
        }
    };
    Ok(Json(points))
}

async fn overview(
    State(state): State<AppState>,
    Extension(identity): Extension<CurrentIdentity>,
    ApiQuery(query): ApiQuery<StatsQuery>,
) -> Result<Json<StatsOverview>, ApiError> {
    Ok(Json(
        state
            .storage
            .stats_overview(&identity.id, query.scope(), query.range())
            .await?,
    ))
}

#[derive(Deserialize)]
struct RequestQuery {
    limit: Option<usize>,
}

/// 活动列表单次最多返回的条数，避免客户端用超大 limit 拉取整表。
const MAX_ACTIVITY_LIMIT: usize = 500;

fn activity_limit(limit: Option<usize>) -> usize {
    limit.unwrap_or(100).min(MAX_ACTIVITY_LIMIT)
}

#[derive(Deserialize)]
struct LeaderboardQuery {
    range: Option<StatsRange>,
    metric: Option<LeaderboardMetric>,
    limit: Option<usize>,
}

async fn activities(
    State(state): State<AppState>,
    Extension(identity): Extension<CurrentIdentity>,
    ApiQuery(query): ApiQuery<RequestQuery>,
) -> Result<Json<Vec<ActivitySummary>>, ApiError> {
    Ok(Json(
        state
            .storage
            .list_activities_with_catalog(
                &identity.id,
                activity_limit(query.limit),
                &state.provider_catalog,
            )
            .await?,
    ))
}

async fn leaderboard(
    State(state): State<AppState>,
    Extension(_identity): Extension<CurrentIdentity>,
    ApiQuery(query): ApiQuery<LeaderboardQuery>,
) -> Result<Json<Vec<UserLeaderboardEntry>>, ApiError> {
    Ok(Json(
        state
            .storage
            .user_leaderboard(
                query.range.unwrap_or_default(),
                query.metric.unwrap_or(LeaderboardMetric::Activities),
                query.limit.unwrap_or(50),
            )
            .await?,
    ))
}

async fn models(
    State(state): State<AppState>,
    Extension(identity): Extension<CurrentIdentity>,
    ApiQuery(query): ApiQuery<ModelStatsQuery>,
) -> Result<Json<Vec<ModelStatsSummary>>, ApiError> {
    Ok(Json(
        state
            .storage
            .model_stats_with_catalog(
                &identity.id,
                query.scope(),
                query.range(),
                &state.provider_catalog,
            )
            .await?,
    ))
}

async fn providers(
    State(state): State<AppState>,
    Extension(identity): Extension<CurrentIdentity>,
    ApiQuery(query): ApiQuery<StatsQuery>,
) -> Result<Json<Vec<ProviderStatsSummary>>, ApiError> {
    Ok(Json(
        state
            .storage
            .provider_stats(
                &identity.id,
                query.scope(),
                query.range(),
                &state.provider_catalog,
            )
            .await?,
    ))
}

#[cfg(test)]
mod tests {
    use super::{activity_limit, MAX_ACTIVITY_LIMIT};

    #[test]
    fn activity_limit_keeps_default_and_caps_oversized_requests() {
        assert_eq!(activity_limit(None), 100);
        assert_eq!(activity_limit(Some(0)), 0);
        assert_eq!(activity_limit(Some(200)), 200);
        assert_eq!(activity_limit(Some(MAX_ACTIVITY_LIMIT)), MAX_ACTIVITY_LIMIT);
        assert_eq!(
            activity_limit(Some(MAX_ACTIVITY_LIMIT + 1)),
            MAX_ACTIVITY_LIMIT
        );
        assert_eq!(activity_limit(Some(usize::MAX)), MAX_ACTIVITY_LIMIT);
    }
}
