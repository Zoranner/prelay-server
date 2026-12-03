use std::{sync::OnceLock, time::Duration};

use axum::http::StatusCode;

use crate::error::AppError;

const DEFAULT_TIMEOUT_SECS: u64 = 300;
const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 10;
const DEFAULT_REQUEST_TIMEOUT_SECS: u64 = 900;
const DEFAULT_RETRY_BACKOFF_MS: u64 = 250;

static UPSTREAM_POLICY: OnceLock<UpstreamPolicy> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpstreamPolicy {
    /// Timeout for establishing an upstream connection, including the TLS handshake.
    pub connect_timeout: Duration,
    /// Idle read timeout for upstream responses; every received chunk restarts it.
    /// It also bounds the request upload and the wait for the response head through
    /// [`send_with_timeout`]. This is an idle timeout, not a request deadline.
    pub read_timeout: Duration,
    /// Total time allowed for candidate dispatch before a successful upstream
    /// response or stream head is obtained. Once a stream is returned it no
    /// longer applies.
    pub request_timeout: Duration,
    pub max_retries: usize,
    pub retry_backoff: Duration,
    pub max_candidates: Option<usize>,
}

impl Default for UpstreamPolicy {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(DEFAULT_CONNECT_TIMEOUT_SECS),
            read_timeout: Duration::from_secs(DEFAULT_TIMEOUT_SECS),
            request_timeout: Duration::from_secs(DEFAULT_REQUEST_TIMEOUT_SECS),
            max_retries: 0,
            retry_backoff: Duration::from_millis(DEFAULT_RETRY_BACKOFF_MS),
            max_candidates: None,
        }
    }
}

impl UpstreamPolicy {
    pub fn from_environment() -> Result<Self, String> {
        Self::from_values_with_request_timeout(
            std::env::var("UPSTREAM_CONNECT_TIMEOUT_SECS")
                .ok()
                .as_deref(),
            std::env::var("UPSTREAM_TIMEOUT_SECS").ok().as_deref(),
            std::env::var("UPSTREAM_REQUEST_TIMEOUT_SECS")
                .ok()
                .as_deref(),
            std::env::var("UPSTREAM_MAX_RETRIES").ok().as_deref(),
            std::env::var("UPSTREAM_RETRY_BACKOFF_MS").ok().as_deref(),
            std::env::var("UPSTREAM_MAX_CANDIDATES").ok().as_deref(),
        )
    }

    pub fn from_values(
        connect_timeout_secs: Option<&str>,
        read_timeout_secs: Option<&str>,
        max_retries: Option<&str>,
        retry_backoff_ms: Option<&str>,
        max_candidates: Option<&str>,
    ) -> Result<Self, String> {
        Self::from_values_with_request_timeout(
            connect_timeout_secs,
            read_timeout_secs,
            None,
            max_retries,
            retry_backoff_ms,
            max_candidates,
        )
    }

    pub fn from_values_with_request_timeout(
        connect_timeout_secs: Option<&str>,
        read_timeout_secs: Option<&str>,
        request_timeout_secs: Option<&str>,
        max_retries: Option<&str>,
        retry_backoff_ms: Option<&str>,
        max_candidates: Option<&str>,
    ) -> Result<Self, String> {
        let connect_timeout_secs =
            parse_positive("UPSTREAM_CONNECT_TIMEOUT_SECS", connect_timeout_secs)?
                .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS);
        let read_timeout_secs = parse_positive("UPSTREAM_TIMEOUT_SECS", read_timeout_secs)?
            .unwrap_or(DEFAULT_TIMEOUT_SECS);
        let request_timeout_secs =
            parse_positive("UPSTREAM_REQUEST_TIMEOUT_SECS", request_timeout_secs)?
                .unwrap_or(DEFAULT_REQUEST_TIMEOUT_SECS);
        let request_timeout = Duration::from_secs(request_timeout_secs);
        if std::time::Instant::now()
            .checked_add(request_timeout)
            .is_none()
        {
            return Err("UPSTREAM_REQUEST_TIMEOUT_SECS is too large".to_string());
        }
        let max_retries = parse_usize("UPSTREAM_MAX_RETRIES", max_retries)?.unwrap_or(0);
        let retry_backoff_ms = parse_usize("UPSTREAM_RETRY_BACKOFF_MS", retry_backoff_ms)?
            .unwrap_or(DEFAULT_RETRY_BACKOFF_MS as usize);
        let max_candidates =
            parse_positive("UPSTREAM_MAX_CANDIDATES", max_candidates)?.map(|value| value as usize);

        Ok(Self {
            connect_timeout: Duration::from_secs(connect_timeout_secs),
            read_timeout: Duration::from_secs(read_timeout_secs),
            request_timeout,
            max_retries,
            retry_backoff: Duration::from_millis(retry_backoff_ms as u64),
            max_candidates,
        })
    }
}

pub fn initialize_from_environment() -> Result<&'static UpstreamPolicy, String> {
    let upstream_policy = UpstreamPolicy::from_environment()?;
    UPSTREAM_POLICY
        .set(upstream_policy)
        .map_err(|_| "upstream policy was already initialized".to_owned())?;
    Ok(policy())
}

pub fn policy() -> &'static UpstreamPolicy {
    UPSTREAM_POLICY.get_or_init(UpstreamPolicy::default)
}

/// Send an upstream request with a bounded upload and response-head wait.
///
/// `reqwest`'s read timeout only starts after the request body has been written. A
/// provider that accepts the connection but stops reading, or never returns response
/// headers, would otherwise hold the request until the downstream gateway times out.
/// Wrapping `send()` makes the existing read timeout cover that whole phase as well.
pub async fn send_with_timeout(
    policy: &UpstreamPolicy,
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response, AppError> {
    let timeout = policy.read_timeout;
    match tokio::time::timeout(timeout, request.send()).await {
        Ok(Ok(response)) => Ok(response),
        Ok(Err(error)) if error.is_timeout() => Err(AppError::Upstream {
            status: Some(StatusCode::GATEWAY_TIMEOUT),
            message: format!(
                "upstream did not return response headers within {}s",
                timeout.as_secs()
            ),
        }),
        // reqwest's Display includes the request URL, which may contain userinfo or
        // private paths. Keep the /v1-facing message free of upstream addresses.
        Ok(Err(_)) => Err(AppError::Upstream {
            status: None,
            message: "upstream connect failed".to_string(),
        }),
        Err(_) => Err(AppError::Upstream {
            status: Some(StatusCode::GATEWAY_TIMEOUT),
            message: format!(
                "upstream did not return response headers within {}s",
                timeout.as_secs()
            ),
        }),
    }
}

/// Retry one HTTP exchange, not the whole candidate attempt.
///
/// Keeping retries at this boundary prevents a transport retry from replaying
/// a successful dialect negotiation. `request` must be cloneable; all current
/// upstream bodies are JSON or byte buffers, but a non-cloneable body still
/// gets the original single attempt instead of being silently duplicated.
pub async fn send_with_retry<P>(
    policy: &UpstreamPolicy,
    retryable_error: P,
    retryable_status: impl Fn(StatusCode) -> bool,
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response, AppError>
where
    P: Fn(&AppError) -> bool,
{
    let Some(template) = request.try_clone() else {
        return send_with_timeout(policy, request).await;
    };
    let mut result = send_with_timeout(policy, request).await;
    for retry_count in 0..policy.max_retries {
        let retry = match &result {
            Ok(response) => retryable_status(response.status()),
            Err(error) => retryable_error(error),
        };
        if !retry {
            return result;
        }
        tracing::debug!(
            retry_attempt = retry_count + 1,
            reason = match &result {
                Ok(response) => format!("status={}", response.status()),
                Err(_) => "transport".to_string(),
            },
            "retrying one upstream HTTP exchange"
        );
        tokio::time::sleep(policy.retry_backoff).await;
        let Some(next) = template.try_clone() else {
            return result;
        };
        result = send_with_timeout(policy, next).await;
    }
    result
}

pub fn build_client(policy: &UpstreamPolicy) -> Result<reqwest::Client, reqwest::Error> {
    reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(policy.connect_timeout)
        .read_timeout(policy.read_timeout)
        .build()
}

/// 供应商配置了代理时使用：显式指定代理，并关闭系统代理探测。
pub fn build_proxied_client(
    policy: &UpstreamPolicy,
    proxy_url: &str,
) -> Result<reqwest::Client, reqwest::Error> {
    let proxy = reqwest::Proxy::all(proxy_url)?;
    reqwest::Client::builder()
        .no_proxy()
        .proxy(proxy)
        .connect_timeout(policy.connect_timeout)
        .read_timeout(policy.read_timeout)
        .build()
}

/// 错误消息和日志里使用的代理地址：去掉 userinfo，避免把凭据带出去。
pub fn redact_proxy_url(value: &str) -> String {
    let Ok(mut url) = reqwest::Url::parse(value) else {
        return "[invalid proxy url]".to_string();
    };
    if url.set_username("").is_err() || url.set_password(None).is_err() {
        return "[invalid proxy url]".to_string();
    }
    url.to_string()
}

/// 按代理地址缓存上游客户端，同一个代理地址复用连接池。
#[derive(Clone, Default)]
pub struct ProviderClientCache {
    clients: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, reqwest::Client>>>,
}

impl ProviderClientCache {
    /// 构造（或取出）走指定代理的客户端；同一地址只建一次。
    pub fn client(
        &self,
        proxy_url: &str,
        policy: &UpstreamPolicy,
    ) -> Result<reqwest::Client, reqwest::Error> {
        if let Some(client) = self.lookup(proxy_url) {
            return Ok(client);
        }
        let client = build_proxied_client(policy, proxy_url)?;
        let mut clients = self
            .clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        Ok(clients
            .entry(proxy_url.to_string())
            .or_insert_with(|| client.clone())
            .clone())
    }

    fn lookup(&self, proxy_url: &str) -> Option<reqwest::Client> {
        self.clients
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(proxy_url)
            .cloned()
    }
}

fn parse_positive(name: &str, value: Option<&str>) -> Result<Option<u64>, String> {
    match value {
        Some(value) => match value.parse::<u64>() {
            Ok(value) if value > 0 => Ok(Some(value)),
            _ => Err(format!("{name} must be a positive integer")),
        },
        None => Ok(None),
    }
}

fn parse_usize(name: &str, value: Option<&str>) -> Result<Option<usize>, String> {
    match value {
        Some(value) => value
            .parse::<usize>()
            .map(Some)
            .map_err(|_| format!("{name} must be a non-negative integer")),
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use axum::http::StatusCode;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    use crate::error::AppError;

    use super::{build_client, send_with_timeout, UpstreamPolicy};

    const TEST_READ_TIMEOUT: Duration = Duration::from_millis(1000);
    const CHUNK_INTERVAL: Duration = Duration::from_millis(250);
    const CHUNK_COUNT: usize = 6;

    fn test_client() -> reqwest::Client {
        build_client(&UpstreamPolicy {
            connect_timeout: Duration::from_secs(1),
            read_timeout: TEST_READ_TIMEOUT,
            request_timeout: Duration::from_secs(30),
            max_retries: 0,
            retry_backoff: Duration::ZERO,
            max_candidates: None,
        })
        .expect("build test upstream client")
    }

    async fn accept_request(listener: &TcpListener) -> TcpStream {
        let (mut socket, _) = listener.accept().await.expect("accept test connection");
        let mut request = [0_u8; 1024];
        let bytes_read = socket.read(&mut request).await.expect("read test request");
        assert!(bytes_read > 0, "test client must send a request");
        socket
    }

    #[tokio::test]
    async fn read_timeout_allows_a_stream_that_keeps_flowing() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let address = listener.local_addr().expect("test listener address");

        let server = tokio::spawn(async move {
            let mut socket = accept_request(&listener).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await
                .expect("write response header");
            for _ in 0..CHUNK_COUNT {
                socket
                    .write_all(b"5\r\nhello\r\n")
                    .await
                    .expect("write response chunk");
                tokio::time::sleep(CHUNK_INTERVAL).await;
            }
            socket
                .write_all(b"0\r\n\r\n")
                .await
                .expect("write response terminator");
        });

        let started = Instant::now();
        let response = test_client()
            .get(format!("http://{address}/"))
            .send()
            .await
            .expect("send test request");
        let body = response.text().await.expect("read streaming response body");
        let elapsed = started.elapsed();

        assert_eq!(body, "hello".repeat(CHUNK_COUNT));
        assert!(
            elapsed > TEST_READ_TIMEOUT,
            "stream must outlast the read timeout: {elapsed:?}"
        );
        server.await.expect("join test server");
    }

    #[tokio::test]
    async fn read_timeout_fails_when_a_stream_stalls() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let address = listener.local_addr().expect("test listener address");

        let server = tokio::spawn(async move {
            let mut socket = accept_request(&listener).await;
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n")
                .await
                .expect("write response head");
            std::future::pending::<()>().await;
        });

        let response = test_client()
            .get(format!("http://{address}/"))
            .send()
            .await
            .expect("send test request");
        let started = Instant::now();
        let error = response.text().await.expect_err("stalled stream must fail");
        let elapsed = started.elapsed();

        assert!(
            elapsed >= TEST_READ_TIMEOUT,
            "stall must outlast the read timeout: {elapsed:?}"
        );
        assert!(error.is_timeout(), "expected a timeout error: {error:?}");
        server.abort();
    }

    #[tokio::test]
    async fn response_head_timeout_fails_when_upstream_never_responds() {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let address = listener.local_addr().expect("test listener address");

        let server = tokio::spawn(async move {
            let _socket = accept_request(&listener).await;
            std::future::pending::<()>().await;
        });

        let policy = UpstreamPolicy {
            connect_timeout: Duration::from_secs(1),
            read_timeout: Duration::from_millis(150),
            request_timeout: Duration::from_secs(30),
            max_retries: 0,
            retry_backoff: Duration::ZERO,
            max_candidates: None,
        };
        let client = build_client(&policy).expect("build test upstream client");
        let error = send_with_timeout(
            &policy,
            client.post(format!("http://{address}/")).body("{}"),
        )
        .await
        .expect_err("silent upstream must time out before returning headers");

        match error {
            AppError::Upstream {
                status: Some(StatusCode::GATEWAY_TIMEOUT),
                message,
            } => assert!(message.contains("did not return response headers")),
            other => panic!("expected a gateway timeout, got {other:?}"),
        }
        server.abort();
    }
}
