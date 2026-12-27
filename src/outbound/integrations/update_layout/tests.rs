use super::{
    resolve_updates_root, single_installer_file_name, target_directory, DEFAULT_UPDATES_DIRECTORY,
};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[test]
fn resolves_updates_root_with_new_env_first_and_legacy_fallback() {
    assert_eq!(DEFAULT_UPDATES_DIRECTORY, "updates");
    assert_eq!(resolve_updates_root(None, None), PathBuf::from("updates"));
    assert_eq!(
        resolve_updates_root(Some(OsStr::new("/new")), Some(OsStr::new("/legacy"))),
        PathBuf::from("/new")
    );
    assert_eq!(
        resolve_updates_root(None, Some(OsStr::new("/legacy"))),
        PathBuf::from("/legacy")
    );
}

#[test]
fn target_directory_validates_target_and_three_part_version() {
    assert_eq!(
        target_directory(Path::new("updates/agent"), "windows", "x64", "26.1.0"),
        Some(PathBuf::from("updates/agent/windows/x64/26.1.0"))
    );
    assert_eq!(
        target_directory(Path::new("updates/agent"), "windows", "x64", ""),
        Some(PathBuf::from("updates/agent/windows/x64"))
    );
    assert_eq!(
        target_directory(Path::new("updates/agent"), "../windows", "x64", "26.1.0"),
        None
    );
    assert_eq!(
        target_directory(Path::new("updates/agent"), "windows", "x64", "26.1"),
        None
    );
}

#[tokio::test]
async fn single_installer_ignores_temporary_download_files() {
    let directory =
        std::env::temp_dir().join(format!("prelay-update-layout-{}", uuid::Uuid::new_v4()));
    tokio::fs::create_dir_all(&directory)
        .await
        .expect("create update directory");
    tokio::fs::write(
        directory.join(".Prelay_0.4.6_x64-setup.exe.leftover.tmp"),
        b"partial",
    )
    .await
    .expect("write temporary download");
    assert_eq!(single_installer_file_name(directory.clone()).await, None);

    tokio::fs::write(directory.join("Prelay_0.4.6_x64-setup.exe"), b"complete")
        .await
        .expect("write published installer");
    assert_eq!(
        single_installer_file_name(directory.clone()).await,
        Some("Prelay_0.4.6_x64-setup.exe".to_string())
    );
    let _ = tokio::fs::remove_dir_all(directory).await;
}
