use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
    Json, Router,
};
use prelay_protocol::{CatalogKind, ExtensionPolicy};
use prelay_server::outbound::integrations::extensions::{
    CatalogError, ExtensionCatalog, ExtensionCatalogConfig,
};
use serde_json::{json, Value};
use tokio::sync::oneshot;

#[derive(Clone, Default)]
struct GiteaMock {
    state: Arc<Mutex<MockState>>,
    repository_requests: Arc<AtomicUsize>,
    active_repository_requests: Arc<AtomicUsize>,
    peak_repository_requests: Arc<AtomicUsize>,
}

#[derive(Default)]
struct MockState {
    repositories: Vec<String>,
    specs: HashMap<String, RepoSpec>,
    list_delay: Duration,
    repository_delay: Duration,
    hard_failure: bool,
    hold_next_list: Option<oneshot::Receiver<()>>,
}

#[derive(Clone)]
struct RepoSpec {
    topics: Value,
    tags: Value,
    tree: Value,
}

fn tag() -> Value {
    let sha = "a".repeat(40);
    json!([{
        "name": "v1.0.0",
        "id": sha,
        "commit": { "sha": "a".repeat(40), "created": "2026-11-27T00:00:00Z" }
    }])
}

fn plugin_spec(topics: &[&str], paths: &[&str]) -> RepoSpec {
    RepoSpec {
        topics: json!({ "topics": topics }),
        tags: tag(),
        tree: json!({
            "tree": paths
                .iter()
                .map(|path| json!({ "path": path, "type": "blob" }))
                .collect::<Vec<_>>()
        }),
    }
}

impl GiteaMock {
    fn new() -> Self {
        Self::default()
    }

    fn add_repository(&self, name: &str, spec: RepoSpec) {
        let mut state = self.state.lock().expect("mock state");
        state.repositories.push(name.to_string());
        state.specs.insert(name.to_string(), spec);
    }

    fn set_list_delay(&self, delay: Duration) {
        self.state.lock().expect("mock state").list_delay = delay;
    }

    fn set_repository_delay(&self, delay: Duration) {
        self.state.lock().expect("mock state").repository_delay = delay;
    }

    /// 用不可重试的 4xx 模拟硬失败，让每个扫描窗口恰好对应一次列表请求。
    fn set_hard_failure(&self, failed: bool) {
        self.state.lock().expect("mock state").hard_failure = failed;
    }

    fn hold_next_list(&self, receiver: oneshot::Receiver<()>) {
        self.state.lock().expect("mock state").hold_next_list = Some(receiver);
    }

    fn repository_requests(&self) -> usize {
        self.repository_requests.load(Ordering::SeqCst)
    }

    fn peak_repository_requests(&self) -> usize {
        self.peak_repository_requests.load(Ordering::SeqCst)
    }

    async fn catalog(&self, cache_ttl_seconds: u64) -> ExtensionCatalog {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind Gitea test server");
        let address = listener.local_addr().expect("read test server address");
        let app = Router::new()
            .route("/api/v1/orgs/agents/repos", get(list_repositories))
            .route("/api/v1/repos/agents/:repository/topics", get(topics))
            .route("/api/v1/repos/agents/:repository/tags", get(tags))
            .route(
                "/api/v1/repos/agents/:repository/git/trees/:commit_sha",
                get(tree),
            )
            .with_state(self.clone());
        tokio::spawn(async move {
            axum::serve(listener, app)
                .await
                .expect("serve Gitea test server");
        });
        ExtensionCatalog::new(
            reqwest::Client::new(),
            ExtensionCatalogConfig::new(
                format!("http://{address}"),
                "agents",
                None,
                cache_ttl_seconds,
            )
            .expect("valid Gitea test configuration"),
        )
    }
}

/// 统计仓库级请求的在途数量，用于验证扫描并发上限。
struct ActiveRequest {
    active: Arc<AtomicUsize>,
}

impl ActiveRequest {
    fn start(mock: &GiteaMock) -> Self {
        let current = mock
            .active_repository_requests
            .fetch_add(1, Ordering::SeqCst)
            + 1;
        mock.peak_repository_requests
            .fetch_max(current, Ordering::SeqCst);
        Self {
            active: mock.active_repository_requests.clone(),
        }
    }
}

impl Drop for ActiveRequest {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn list_repositories(State(mock): State<GiteaMock>) -> Response {
    mock.repository_requests.fetch_add(1, Ordering::SeqCst);
    let (list_delay, hard_failure, repositories, hold) = {
        let mut state = mock.state.lock().expect("mock state");
        (
            state.list_delay,
            state.hard_failure,
            state.repositories.clone(),
            state.hold_next_list.take(),
        )
    };
    if let Some(hold) = hold {
        let _ = hold.await;
    }
    tokio::time::sleep(list_delay).await;
    if hard_failure {
        return StatusCode::FORBIDDEN.into_response();
    }
    Json(
        repositories
            .into_iter()
            .map(|name| json!({ "name": name }))
            .collect::<Vec<_>>(),
    )
    .into_response()
}

async fn repository_payload(
    mock: &GiteaMock,
    repository: &str,
    select: impl Fn(&RepoSpec) -> Value,
) -> Response {
    let _active = ActiveRequest::start(mock);
    let (delay, payload) = {
        let state = mock.state.lock().expect("mock state");
        (
            state.repository_delay,
            state.specs.get(repository).map(select),
        )
    };
    tokio::time::sleep(delay).await;
    match payload {
        Some(value) => Json(value).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn topics(State(mock): State<GiteaMock>, Path(repository): Path<String>) -> Response {
    repository_payload(&mock, &repository, |spec| spec.topics.clone()).await
}

async fn tags(State(mock): State<GiteaMock>, Path(repository): Path<String>) -> Response {
    repository_payload(&mock, &repository, |spec| spec.tags.clone()).await
}

async fn tree(
    State(mock): State<GiteaMock>,
    Path((repository, _commit_sha)): Path<(String, String)>,
) -> Response {
    repository_payload(&mock, &repository, |spec| spec.tree.clone()).await
}

async fn concurrent_lists(
    catalog: &ExtensionCatalog,
    requests: usize,
) -> Vec<Result<Vec<prelay_protocol::ExtensionSummary>, CatalogError>> {
    let tasks = (0..requests)
        .map(|_| {
            let catalog = catalog.clone();
            tokio::spawn(async move { catalog.list(CatalogKind::Plugin).await })
        })
        .collect::<Vec<_>>();
    let mut results = Vec::new();
    for task in tasks {
        results.push(task.await.expect("list task joins"));
    }
    results
}

async fn wait_until(mut condition: impl FnMut() -> bool, message: &str) {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !condition() {
        assert!(Instant::now() < deadline, "{message}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_cold_lists_share_a_single_scan() {
    let mock = GiteaMock::new();
    mock.add_repository("alpha", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    mock.add_repository("beta", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    mock.set_list_delay(Duration::from_millis(100));
    let catalog = mock.catalog(300).await;

    let results = concurrent_lists(&catalog, 8).await;

    assert_eq!(
        mock.repository_requests(),
        1,
        "a cold cache must trigger exactly one scan regardless of concurrent readers"
    );
    for result in results {
        let packages = result.expect("every concurrent list succeeds");
        let names = packages
            .iter()
            .map(|package| package.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["alpha", "beta"]);
        assert!(packages
            .iter()
            .all(|package| package.policy == ExtensionPolicy::Normal));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_cold_lists_share_a_failed_scan() {
    let mock = GiteaMock::new();
    mock.add_repository("alpha", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    mock.set_list_delay(Duration::from_millis(100));
    mock.set_hard_failure(true);
    let catalog = mock.catalog(300).await;

    let results = concurrent_lists(&catalog, 8).await;

    assert_eq!(
        mock.repository_requests(),
        1,
        "a failed cold scan must be shared instead of retried per waiter"
    );
    for result in results {
        assert_eq!(result.unwrap_err(), CatalogError::Unavailable);
    }
}

#[tokio::test]
async fn failed_scan_is_not_retried_inside_the_backoff_window() {
    let mock = GiteaMock::new();
    mock.add_repository("alpha", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    mock.set_hard_failure(true);
    let catalog = mock.catalog(1).await;

    assert_eq!(
        catalog.list(CatalogKind::Plugin).await.unwrap_err(),
        CatalogError::Unavailable
    );
    assert_eq!(
        catalog.list(CatalogKind::Plugin).await.unwrap_err(),
        CatalogError::Unavailable
    );
    assert_eq!(
        mock.repository_requests(),
        1,
        "requests inside the backoff window must fail fast instead of rescanning"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn expired_cache_serves_stale_while_a_blocked_revalidation_runs() {
    let mock = GiteaMock::new();
    mock.add_repository("alpha", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    let catalog = mock.catalog(1).await;

    assert_eq!(catalog.list(CatalogKind::Plugin).await.unwrap().len(), 1);
    assert_eq!(mock.repository_requests(), 1);

    mock.add_repository("beta", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    let (release, hold) = oneshot::channel();
    mock.hold_next_list(hold);
    tokio::time::sleep(Duration::from_millis(1100)).await;

    let stale = tokio::time::timeout(Duration::from_secs(5), catalog.list(CatalogKind::Plugin))
        .await
        .expect("an expired cache must answer without waiting for the revalidation")
        .unwrap();
    assert_eq!(
        stale.len(),
        1,
        "an expired cache must answer with the previous snapshot"
    );

    wait_until(
        || mock.repository_requests() == 2,
        "the expired read must schedule exactly one background revalidation",
    )
    .await;
    for _ in 0..4 {
        assert_eq!(catalog.list(CatalogKind::Plugin).await.unwrap().len(), 1);
    }
    assert_eq!(
        mock.repository_requests(),
        2,
        "readers must not enqueue further revalidations while one is running"
    );

    release.send(()).expect("release the blocked revalidation");
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let packages = catalog.list(CatalogKind::Plugin).await.unwrap();
        if packages.len() == 2 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the background revalidation must publish the refreshed snapshot"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn failed_revalidation_keeps_serving_stale_without_retry_storm() {
    let mock = GiteaMock::new();
    mock.add_repository("alpha", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    let catalog = mock.catalog(2).await;

    assert_eq!(catalog.list(CatalogKind::Plugin).await.unwrap().len(), 1);

    mock.set_hard_failure(true);
    tokio::time::sleep(Duration::from_millis(2100)).await;

    assert_eq!(
        catalog.list(CatalogKind::Plugin).await.unwrap().len(),
        1,
        "a failed revalidation must keep serving the previous snapshot"
    );
    wait_until(
        || mock.repository_requests() == 2,
        "the expired read must start one revalidation",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(200)).await;

    for _ in 0..5 {
        assert_eq!(catalog.list(CatalogKind::Plugin).await.unwrap().len(), 1);
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        mock.repository_requests(),
        2,
        "a failed revalidation must not be retried before the backoff window ends"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn bounded_scan_concurrency_limits_inflight_repository_requests() {
    let mock = GiteaMock::new();
    for index in 0..12 {
        mock.add_repository(
            &format!("repo-{index:02}"),
            plugin_spec(&[], &["skills/demo/SKILL.md"]),
        );
    }
    mock.set_repository_delay(Duration::from_millis(30));
    let catalog = mock.catalog(300).await;

    let packages = catalog.list(CatalogKind::Plugin).await.unwrap();

    assert_eq!(packages.len(), 12);
    let peak = mock.peak_repository_requests();
    assert!(
        peak <= 6,
        "the scan must cap concurrent repository requests, peak was {peak}"
    );
    assert!(
        peak >= 2,
        "the scan must actually run repository requests concurrently, peak was {peak}"
    );
}

#[tokio::test]
async fn sorts_entries_and_skips_normal_packages_with_invalid_content() {
    let mock = GiteaMock::new();
    mock.add_repository("zeta", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    mock.add_repository("skip-me", plugin_spec(&[], &["README.md"]));
    mock.add_repository("alpha", plugin_spec(&[], &["skills/demo/SKILL.md"]));
    let catalog = mock.catalog(300).await;

    let packages = catalog.list(CatalogKind::Plugin).await.unwrap();
    let names = packages
        .iter()
        .map(|package| package.name.as_str())
        .collect::<Vec<_>>();
    assert_eq!(names, ["alpha", "zeta"]);
}
