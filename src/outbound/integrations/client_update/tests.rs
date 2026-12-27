use super::{
    build_http_client, cache_directory_for_target, cleanup_stale_staged_installers,
    client_update_proxy_from_value, is_windows_nsis_asset, normalize_version, validate_repository,
    windows_nsis_target, CachedClientUpdate, ClientUpdateCache, GithubReleaseAsset,
    STAGING_DIRECTORY_NAME,
};
use prelay_protocol::ClientUpdateTarget;
use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    sync::oneshot,
};

fn temporary_cache_directory() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("prelay-client-update-{}", uuid::Uuid::new_v4()))
}

fn windows_target() -> ClientUpdateTarget {
    ClientUpdateTarget {
        platform: "windows".to_string(),
        architecture: "x64".to_string(),
    }
}

fn unreachable_asset() -> GithubReleaseAsset {
    GithubReleaseAsset {
        name: "Prelay_0.2.1_x64-setup.exe".to_string(),
        // 端口 1 上的连接会立即被拒绝：如果实现没有跳过下载，这里必然失败。
        browser_download_url: "http://127.0.0.1:1/never".to_string(),
    }
}

fn release_installer() -> CachedClientUpdate {
    CachedClientUpdate {
        version: "0.2.1".to_string(),
        file_name: "Prelay_0.2.1_x64-setup.exe".to_string(),
    }
}

/// 直连客户端：测试地址必须真正走网络层被拒绝，而不是被系统代理接管。
fn direct_client() -> reqwest::Client {
    reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("build direct test client")
}

#[tokio::test]
async fn keeps_an_already_cached_installer_instead_of_downloading_it_again() {
    let cache_directory = temporary_cache_directory();
    let target = windows_target();
    let directory = cache_directory_for_target(&cache_directory, &target, "0.2.1")
        .expect("valid cache directory");
    tokio::fs::create_dir_all(&directory)
        .await
        .expect("create cache directory");
    let installer = directory.join("Prelay_0.2.1_x64-setup.exe");
    tokio::fs::write(&installer, b"cached")
        .await
        .expect("seed cached installer");
    let leftover = directory.join(".Prelay_0.2.1_x64-setup.exe.leftover.tmp");
    tokio::fs::write(&leftover, b"partial")
        .await
        .expect("seed leftover temporary installer");

    let cache = ClientUpdateCache::new(
        direct_client(),
        "Zoranner/prelay-client".to_string(),
        cache_directory.clone(),
    );
    cache
        .download_asset(&unreachable_asset(), &release_installer(), &target)
        .await
        .expect("a cached installer needs no download");

    let content = tokio::fs::read(&installer)
        .await
        .expect("read cached installer");
    assert_eq!(content, b"cached");
    assert!(
        !tokio::fs::try_exists(&leftover)
            .await
            .expect("check leftover temporary installer"),
        "a cached installer must clean leftover temporary downloads"
    );
    let _ = tokio::fs::remove_dir_all(&cache_directory).await;
}

#[tokio::test]
async fn still_downloads_when_the_cached_installer_is_missing() {
    let cache_directory = temporary_cache_directory();
    let target = windows_target();
    let cache = ClientUpdateCache::new(
        direct_client(),
        "Zoranner/prelay-client".to_string(),
        cache_directory.clone(),
    );

    let error = cache
        .download_asset(&unreachable_asset(), &release_installer(), &target)
        .await
        .expect_err("a missing installer must be downloaded");
    let message = format!("{error:#}");
    assert!(
        message.contains("download client installer")
            || message.contains("client installer download failed"),
        "unexpected download error: {message}"
    );
    let _ = tokio::fs::remove_dir_all(&cache_directory).await;
}

#[tokio::test]
async fn keeps_an_installer_hidden_until_its_download_completes() {
    let cache_directory = temporary_cache_directory();
    let target = windows_target();
    let payload = b"complete client installer payload".to_vec();
    let split = payload.len() / 2;
    let payload_length = payload.len();

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind test listener");
    let address = listener.local_addr().expect("test listener address");
    let (first_chunk_sent, first_chunk_sent_rx) = oneshot::channel();
    let (release_remaining, release_remaining_rx) = oneshot::channel();
    let response_body = payload.clone();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accept test connection");
        let mut request = [0_u8; 4096];
        let _ = socket.read(&mut request).await.expect("read test request");
        socket
            .write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {payload_length}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .expect("write test response headers");
        socket
            .write_all(&response_body[..split])
            .await
            .expect("write first installer chunk");
        socket.flush().await.expect("flush first installer chunk");
        let _ = first_chunk_sent.send(());
        let _ = release_remaining_rx.await;
        socket
            .write_all(&response_body[split..])
            .await
            .expect("write last installer chunk");
    });

    let cache = ClientUpdateCache::new(
        direct_client(),
        "Zoranner/prelay-client".to_string(),
        cache_directory.clone(),
    );
    let update = CachedClientUpdate {
        version: "0.4.6".to_string(),
        file_name: "Prelay_0.4.6_x64-setup.exe".to_string(),
    };
    let download = tokio::spawn({
        let cache = cache.clone();
        let update = update.clone();
        let target = target.clone();
        async move {
            let asset = GithubReleaseAsset {
                name: update.file_name().to_string(),
                browser_download_url: format!("http://{address}/{}", update.file_name()),
            };
            cache.download_asset(&asset, &update, &target).await
        }
    });

    tokio::time::timeout(Duration::from_secs(5), first_chunk_sent_rx)
        .await
        .expect("first installer chunk sent in time")
        .expect("first installer chunk signal");
    wait_for_temporary_installer(&cache_directory).await;

    assert!(
        cache.latest(&target).await.is_none(),
        "an in-progress installer must not be published as an update"
    );

    release_remaining
        .send(())
        .expect("release remaining installer bytes");
    download
        .await
        .expect("join installer download")
        .expect("download full installer");
    server.await.expect("join test server");

    let available = cache.latest(&target).await.expect("published installer");
    assert_eq!(available.version, "0.4.6");
    assert_eq!(available.file_name(), "Prelay_0.4.6_x64-setup.exe");
    let published = cache_directory
        .join("windows")
        .join("x64")
        .join("0.4.6")
        .join("Prelay_0.4.6_x64-setup.exe");
    assert_eq!(
        tokio::fs::read(&published)
            .await
            .expect("read published installer"),
        payload
    );
    let _ = tokio::fs::remove_dir_all(&cache_directory).await;
}

async fn wait_for_temporary_installer(root: &Path) {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if contains_temporary_installer(root).await {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("temporary installer created while downloading");
}

async fn contains_temporary_installer(root: &Path) -> bool {
    let mut directories = vec![PathBuf::from(root)];
    while let Some(directory) = directories.pop() {
        let Ok(mut entries) = tokio::fs::read_dir(&directory).await else {
            continue;
        };
        while let Ok(Some(entry)) = entries.next_entry().await {
            let Ok(file_type) = entry.file_type().await else {
                continue;
            };
            if file_type.is_dir() {
                directories.push(entry.path());
            } else if entry.file_name().to_string_lossy().ends_with(".tmp") {
                return true;
            }
        }
    }
    false
}

#[tokio::test]
async fn ignores_leftover_temporary_installers_next_to_a_published_package() {
    let cache_directory = temporary_cache_directory();
    let target = windows_target();
    let directory = cache_directory_for_target(&cache_directory, &target, "0.4.6")
        .expect("valid cache directory");
    tokio::fs::create_dir_all(&directory)
        .await
        .expect("create version directory");
    tokio::fs::write(
        directory.join(".Prelay_0.4.6_x64-setup.exe.leftover.tmp"),
        b"partial",
    )
    .await
    .expect("write leftover temporary installer");
    let cache = ClientUpdateCache::new(
        direct_client(),
        "Zoranner/prelay-client".to_string(),
        cache_directory.clone(),
    );
    assert!(
        cache.latest(&target).await.is_none(),
        "a temporary download must not be published as an update"
    );

    tokio::fs::write(directory.join("Prelay_0.4.6_x64-setup.exe"), b"complete")
        .await
        .expect("write published installer");
    let update = cache.latest(&target).await.expect("published installer");
    assert_eq!(update.version, "0.4.6");
    assert_eq!(update.file_name(), "Prelay_0.4.6_x64-setup.exe");
    let _ = tokio::fs::remove_dir_all(&cache_directory).await;
}

#[tokio::test]
async fn cleans_stale_staged_installers_but_keeps_fresh_ones() {
    let cache_directory = temporary_cache_directory();
    let staging_directory = cache_directory.join(STAGING_DIRECTORY_NAME);
    tokio::fs::create_dir_all(&staging_directory)
        .await
        .expect("create staging directory");
    let stale = staging_directory.join(".stale-installer.tmp");
    let fresh = staging_directory.join(".fresh-installer.tmp");
    tokio::fs::write(&stale, b"stale")
        .await
        .expect("write stale staged installer");
    tokio::fs::write(&fresh, b"fresh")
        .await
        .expect("write fresh staged installer");

    let now = SystemTime::now();
    let stale_file = std::fs::File::options()
        .write(true)
        .open(&stale)
        .expect("open stale staged installer");
    stale_file
        .set_modified(now - Duration::from_secs(25 * 60 * 60))
        .expect("age stale staged installer");
    cleanup_stale_staged_installers(&staging_directory, now).await;

    assert!(
        !tokio::fs::try_exists(&stale)
            .await
            .expect("check stale staged installer"),
        "stale staged downloads must be removed"
    );
    assert!(
        tokio::fs::try_exists(&fresh)
            .await
            .expect("check fresh staged installer"),
        "fresh staged downloads must be kept"
    );
    let _ = tokio::fs::remove_dir_all(&cache_directory).await;
}

#[test]
fn stores_client_updates_in_the_client_product_directory_by_default() {
    let root = super::super::update_layout::resolve_updates_root(None, None);
    assert_eq!(root.join("client"), Path::new("updates").join("client"));
}

#[test]
fn selects_tauri_windows_nsis_installer() {
    assert!(is_windows_nsis_asset("Prelay_0.2.0_x64-setup.exe"));
    assert!(!is_windows_nsis_asset("Prelay_0.2.0_x64_en-US.msi"));
    assert!(!is_windows_nsis_asset("Prelay_0.2.0_x64.AppImage"));
}

#[test]
fn validates_repository_and_version_values_before_using_them_as_paths() {
    assert!(validate_repository("Zoranner/prelay-client").is_ok());
    assert!(validate_repository("https://github.com/Zoranner/prelay-client").is_err());
    assert_eq!(normalize_version("v0.2.0").unwrap(), "0.2.0");
    assert!(normalize_version("../../installer").is_err());
}

#[test]
fn selects_original_installers_from_the_requested_target_directory() {
    let target = ClientUpdateTarget {
        platform: "windows".to_string(),
        architecture: "x64".to_string(),
    };
    assert_eq!(
        cache_directory_for_target(Path::new("updates/client"), &target, "0.3.0").unwrap(),
        Path::new("updates/client/windows/x64/0.3.0")
    );
    assert_eq!(
        windows_nsis_target("Prelay_0.3.0_arm64-setup.exe")
            .unwrap()
            .architecture,
        "arm64"
    );
}

#[test]
fn accepts_an_optional_client_update_proxy() {
    assert_eq!(client_update_proxy_from_value(None).unwrap(), None);
    assert_eq!(client_update_proxy_from_value(Some("  ")).unwrap(), None);
    assert_eq!(
        client_update_proxy_from_value(Some(" http://127.0.0.1:7890 ")).unwrap(),
        Some("http://127.0.0.1:7890".to_string())
    );
}

#[test]
fn rejects_an_invalid_client_update_proxy() {
    let error = build_http_client(Duration::ZERO, Duration::ZERO, Some("not a URL"))
        .expect_err("invalid proxy should be rejected");

    assert!(format!("{error:#}").contains("CLIENT_UPDATE_PROXY"));
}
