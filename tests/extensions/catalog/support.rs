use prelay_server::outbound::integrations::extensions::{ExtensionCatalog, ExtensionCatalogConfig};

/// 启动一个本地 Gitea 替身，并把目录客户端指向它。
pub(super) async fn serve_catalog(app: axum::Router) -> ExtensionCatalog {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind Gitea test server");
    let address = listener.local_addr().expect("read test server address");
    tokio::spawn(async move {
        axum::serve(listener, app)
            .await
            .expect("serve Gitea test server");
    });
    ExtensionCatalog::new(
        reqwest::Client::new(),
        ExtensionCatalogConfig::new(format!("http://{address}"), "agents", None, 300)
            .expect("valid Gitea test configuration"),
    )
}
