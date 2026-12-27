use super::{resolve_updates_root, target_directory, DEFAULT_UPDATES_DIRECTORY};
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
