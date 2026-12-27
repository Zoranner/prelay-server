use super::AgentUpdateStore;
use prelay_protocol::AgentUpdateTarget;
use std::path::{Path, PathBuf};

fn temporary_root() -> PathBuf {
    std::env::temp_dir().join(format!("prelay-agent-update-{}", uuid::Uuid::new_v4()))
}

fn windows_target() -> AgentUpdateTarget {
    AgentUpdateTarget {
        platform: "windows".to_string(),
        architecture: "x64".to_string(),
    }
}

async fn write_installer(root: &Path, version: &str, file_name: &str, bytes: &[u8]) -> PathBuf {
    let directory = root.join("windows").join("x64").join(version);
    tokio::fs::create_dir_all(&directory)
        .await
        .expect("create version directory");
    let path = directory.join(file_name);
    tokio::fs::write(&path, bytes)
        .await
        .expect("write installer");
    path
}

#[tokio::test]
async fn selects_the_highest_version_with_one_safe_file() {
    let root = temporary_root();
    let target = windows_target();
    write_installer(&root, "26.1.0", "OpenAI.Codex_26.1.0_x64.exe", b"old").await;
    let expected = write_installer(&root, "26.2.0", "OpenAI.Codex_26.2.0_x64.exe", b"new").await;
    write_installer(&root, "latest", "banana.exe", b"bad").await;
    write_installer(&root, "26.4.0", "two-a.exe", b"a").await;
    write_installer(&root, "26.4.0", "two-b.exe", b"b").await;
    write_installer(&root, "26.5.0", "bad name.exe", b"bad").await;

    let store = AgentUpdateStore::new(root.clone());
    let update = store.latest(&target).await.expect("latest agent update");
    assert_eq!(update.version, "26.2.0");
    assert_eq!(update.file_name(), "OpenAI.Codex_26.2.0_x64.exe");
    assert_eq!(update.installer_path(&root, &target), Some(expected));
    let _ = tokio::fs::remove_dir_all(root).await;
}

#[tokio::test]
async fn returns_none_when_no_valid_package_exists() {
    let root = temporary_root();
    let target = windows_target();
    write_installer(&root, "26.1.0", "one.exe", b"1").await;
    write_installer(&root, "26.1.0", "two.exe", b"2").await;
    let store = AgentUpdateStore::new(root.clone());
    assert!(store.latest(&target).await.is_none());

    let invalid_target = AgentUpdateTarget {
        platform: "..".to_string(),
        architecture: "x64".to_string(),
    };
    assert!(store.latest(&invalid_target).await.is_none());
    let _ = tokio::fs::remove_dir_all(root).await;
}
