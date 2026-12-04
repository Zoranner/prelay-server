use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, BufReader, Write},
    path::Path,
};

use serde::{Deserialize, Serialize};

use super::{
    layout::{date_from_system_time, local_date, thread_id_from_file},
    support::is_safe_path_segment,
    RolloutStore,
};
use crate::domain::activity::rollout::{ConversationMeta, RolloutError};

const LAYOUT_MIGRATION_VERSION: u8 = 1;
const LAYOUT_MIGRATION_FILE: &str = ".rollout-layout-migration.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct LayoutMove {
    pub(crate) old: String,
    pub(crate) new: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct RolloutLayoutMigration {
    version: u8,
    pub(crate) moves: Vec<LayoutMove>,
    /// 旧布局下的派生索引；迁移后直接删除，由服务首次访问时重建。
    pub(crate) indexes: Vec<String>,
}

impl RolloutStore {
    pub(crate) fn load_pending_layout_migration(
        &self,
    ) -> Result<Option<RolloutLayoutMigration>, RolloutError> {
        let path = self.root.join(LAYOUT_MIGRATION_FILE);
        let bytes = match fs::read(&path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };
        let migration = serde_json::from_slice::<RolloutLayoutMigration>(&bytes)?;
        if migration.version != LAYOUT_MIGRATION_VERSION {
            return Err(RolloutError::InvalidPath(format!(
                "unsupported rollout layout migration version {}",
                migration.version
            )));
        }
        for mapping in &migration.moves {
            self.checked_absolute_path(&mapping.old)?;
            self.checked_absolute_path(&mapping.new)?;
        }
        for index in &migration.indexes {
            self.checked_absolute_path(index)?;
        }
        Ok(Some(migration))
    }

    pub(crate) fn plan_layout_migration(
        &self,
        preferred_dates: &HashMap<String, String>,
    ) -> Result<Option<RolloutLayoutMigration>, RolloutError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(error.into()),
        };

        let mut moves = Vec::new();
        let mut indexes = Vec::new();
        for entry in entries {
            let entry = entry?;
            if !entry.file_type()?.is_dir() {
                continue;
            }
            let Some(identity_id) = entry.file_name().to_str().map(str::to_string) else {
                continue;
            };
            if !is_safe_path_segment(&identity_id) {
                continue;
            }
            let identity_dir = entry.path();
            let mut threads = BTreeMap::<String, Vec<String>>::new();
            for file in fs::read_dir(&identity_dir)? {
                let file = file?;
                if !file.file_type()?.is_file() {
                    continue;
                }
                let Some(name) = file.file_name().to_str().map(str::to_string) else {
                    continue;
                };
                if name.ends_with(".jsonl") {
                    let Some(thread_id) = thread_id_from_file(&name) else {
                        continue;
                    };
                    if is_safe_path_segment(&thread_id) {
                        threads.entry(thread_id).or_default().push(name);
                    }
                } else if name.ends_with(".index") && name.contains(".jsonl") {
                    indexes.push(format!("{identity_id}/{name}"));
                }
            }

            for (thread_id, mut files) in threads {
                files.sort();
                let base_name = format!("{thread_id}.jsonl");
                let date_source = files
                    .iter()
                    .find(|name| **name == base_name)
                    .or_else(|| files.first())
                    .expect("thread group is not empty");
                let preferred = preferred_dates
                    .get(&format!("{identity_id}/{thread_id}"))
                    .map(String::as_str);
                let date = thread_created_date(&identity_dir.join(date_source), preferred)?;
                let day = date.format("%Y/%m/%d");
                for name in files {
                    moves.push(LayoutMove {
                        old: format!("{identity_id}/{name}"),
                        new: format!("{identity_id}/{day}/{name}"),
                    });
                }
            }
        }

        if moves.is_empty() && indexes.is_empty() {
            return Ok(None);
        }
        moves.sort_by(|left, right| left.old.cmp(&right.old));
        indexes.sort();
        indexes.dedup();
        Ok(Some(RolloutLayoutMigration {
            version: LAYOUT_MIGRATION_VERSION,
            moves,
            indexes,
        }))
    }

    pub(crate) fn persist_layout_migration(
        &self,
        migration: &RolloutLayoutMigration,
    ) -> Result<(), RolloutError> {
        let path = self.root.join(LAYOUT_MIGRATION_FILE);
        let temporary = self.root.join(format!(
            ".{LAYOUT_MIGRATION_FILE}.{}.tmp",
            uuid::Uuid::new_v4()
        ));
        let bytes = serde_json::to_vec(migration)?;
        let result = (|| -> Result<(), RolloutError> {
            let mut file = OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
            drop(file);
            if path.exists() {
                return Err(RolloutError::InvalidPath(format!(
                    "rollout layout migration manifest already exists: {}",
                    path.display()
                )));
            }
            fs::rename(&temporary, &path)?;
            sync_directory(&self.root);
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }

    pub(crate) fn apply_layout_migration(
        &self,
        migration: &RolloutLayoutMigration,
    ) -> Result<(), RolloutError> {
        for mapping in &migration.moves {
            let old = self.checked_absolute_path(&mapping.old)?;
            let new = self.checked_absolute_path(&mapping.new)?;
            if old.is_file() {
                if new.exists() {
                    return Err(RolloutError::InvalidPath(format!(
                        "rollout layout migration target already exists: {}",
                        new.display()
                    )));
                }
                let parent = new.parent().ok_or_else(|| {
                    RolloutError::InvalidPath(format!("{} has no parent", new.display()))
                })?;
                fs::create_dir_all(parent)?;
                fs::rename(&old, &new)?;
                sync_directory(parent);
                if let Some(old_parent) = old.parent() {
                    sync_directory(old_parent);
                }
            } else if !new.is_file() {
                return Err(RolloutError::InvalidPath(format!(
                    "rollout layout migration source and target are both missing: {}",
                    old.display()
                )));
            }
        }

        for index in &migration.indexes {
            let path = self.checked_absolute_path(index)?;
            match fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            if let Some(parent) = path.parent() {
                sync_directory(parent);
            }
        }

        self.clear_thread_locations();
        Ok(())
    }

    pub(crate) fn clear_layout_migration(&self) -> Result<(), RolloutError> {
        let path = self.root.join(LAYOUT_MIGRATION_FILE);
        match fs::remove_file(&path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        sync_directory(&self.root);
        Ok(())
    }
}

fn thread_created_date(
    path: &Path,
    preferred: Option<&str>,
) -> Result<chrono::NaiveDate, RolloutError> {
    let mut first_event_date = None;
    if let Ok(file) = File::open(path) {
        let mut reader = BufReader::new(file);
        let mut line = String::new();
        let mut lines_read = 0;
        if reader.read_line(&mut line).is_ok() {
            lines_read = 1;
            if let Ok(meta) = serde_json::from_str::<ConversationMeta>(&line) {
                if let Some(date) = local_date(&meta.created_at) {
                    return Ok(date);
                }
            }
            first_event_date = event_time_date(&line);
        }
        while first_event_date.is_none() && lines_read < 64 {
            line.clear();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => break,
                Ok(_) => {
                    lines_read += 1;
                    first_event_date = event_time_date(&line);
                }
            }
        }
    }
    if let Some(date) = preferred.and_then(local_date) {
        return Ok(date);
    }
    if let Some(date) = first_event_date {
        return Ok(date);
    }
    let modified = fs::metadata(path)?.modified()?;
    Ok(date_from_system_time(modified))
}

fn event_time_date(line: &str) -> Option<chrono::NaiveDate> {
    let value = serde_json::from_str::<serde_json::Value>(line).ok()?;
    let time = value
        .get("time")
        .or_else(|| value.get("timestamp"))
        .and_then(serde_json::Value::as_str)?;
    local_date(time)
}

#[cfg(unix)]
fn sync_directory(path: &Path) {
    if let Ok(file) = File::open(path) {
        let _ = file.sync_all();
    }
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) {}

#[cfg(test)]
mod tests {
    use std::{collections::HashMap, fs};

    use super::RolloutStore;

    #[test]
    fn plans_and_applies_the_date_layout_migration() {
        let root = tempfile::tempdir().expect("temp rollout root");
        let identity = root.path().join("identity-1");
        fs::create_dir_all(&identity).expect("create identity");
        fs::write(
            identity.join("thread-1.jsonl"),
            "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-1\",\"created_at\":\"2026-12-04T10:00:00+08:00\"}\n",
        )
        .expect("write thread");
        fs::write(
            identity.join("thread-1.recovered.jsonl"),
            "{\"seq\":2,\"time\":\"2026-12-04T10:00:01+08:00\",\"type\":\"message\",\"payload\":{}}\n",
        )
        .expect("write recovered thread");
        fs::write(identity.join("thread-1.jsonl.index"), b"{}").expect("write index");

        let store = RolloutStore::new(root.path().to_path_buf());
        let migration = store
            .plan_layout_migration(&HashMap::new())
            .expect("plan migration")
            .expect("migration exists");
        assert_eq!(migration.moves.len(), 2);
        assert_eq!(
            migration.moves[0].new,
            "identity-1/2026/12/04/thread-1.jsonl"
        );
        assert_eq!(
            migration.moves[1].new,
            "identity-1/2026/12/04/thread-1.recovered.jsonl"
        );
        assert_eq!(migration.indexes, vec!["identity-1/thread-1.jsonl.index"]);

        store
            .persist_layout_migration(&migration)
            .expect("persist manifest");
        store
            .apply_layout_migration(&migration)
            .expect("apply migration");
        assert!(root
            .path()
            .join("identity-1/2026/12/04/thread-1.jsonl")
            .is_file());
        assert!(root
            .path()
            .join("identity-1/2026/12/04/thread-1.recovered.jsonl")
            .is_file());
        assert!(!identity.join("thread-1.jsonl").exists());
        assert!(!identity.join("thread-1.recovered.jsonl").exists());
        assert!(!identity.join("thread-1.jsonl.index").exists());
        let reopened = RolloutStore::new(root.path().to_path_buf());
        assert_eq!(
            reopened
                .locate_thread_base("identity-1", "thread-1")
                .expect("locate migrated thread")
                .as_deref(),
            Some("identity-1/2026/12/04/thread-1.jsonl")
        );

        store.clear_layout_migration().expect("clear manifest");
        assert!(store
            .load_pending_layout_migration()
            .expect("load manifest")
            .is_none());
    }

    #[test]
    fn resumes_a_migration_after_files_were_already_moved() {
        let root = tempfile::tempdir().expect("temp rollout root");
        let identity = root.path().join("identity-1");
        fs::create_dir_all(identity.join("2026/12/04")).expect("create dated dir");
        fs::write(
            identity.join("2026/12/04/thread-1.jsonl"),
            "{\"v\":1,\"type\":\"meta\",\"thread_id\":\"thread-1\",\"created_at\":\"2026-12-04T10:00:00+08:00\"}\n",
        )
        .expect("write thread");

        let store = RolloutStore::new(root.path().to_path_buf());
        let migration = super::RolloutLayoutMigration {
            version: super::LAYOUT_MIGRATION_VERSION,
            moves: vec![super::LayoutMove {
                old: "identity-1/thread-1.jsonl".to_string(),
                new: "identity-1/2026/12/04/thread-1.jsonl".to_string(),
            }],
            indexes: vec!["identity-1/thread-1.jsonl.index".to_string()],
        };

        store
            .apply_layout_migration(&migration)
            .expect("resume migration");
    }

    #[test]
    fn uses_the_first_legacy_event_day_before_the_file_mtime() {
        let root = tempfile::tempdir().expect("temp rollout root");
        let identity = root.path().join("identity-1");
        fs::create_dir_all(&identity).expect("create identity");
        fs::write(
            identity.join("thread-legacy.jsonl"),
            concat!(
                "{\"seq\":1,\"timestamp\":\"2026-11-17T12:00:00Z\",\"type\":\"session_meta\",\"payload\":{}}\n",
                "{\"seq\":2,\"timestamp\":\"2026-12-01T12:00:00Z\",\"type\":\"message\",\"payload\":{}}\n",
            ),
        )
        .expect("write legacy thread");

        let store = RolloutStore::new(root.path().to_path_buf());
        let migration = store
            .plan_layout_migration(&HashMap::new())
            .expect("plan migration")
            .expect("migration exists");
        assert_eq!(
            migration.moves[0].new,
            "identity-1/2026/11/17/thread-legacy.jsonl"
        );
    }

    #[test]
    fn prefers_the_database_creation_day_for_a_legacy_file() {
        let root = tempfile::tempdir().expect("temp rollout root");
        let identity = root.path().join("identity-1");
        fs::create_dir_all(&identity).expect("create identity");
        fs::write(
            identity.join("thread-legacy.jsonl"),
            "{\"seq\":1,\"timestamp\":\"2026-11-17T12:00:00Z\",\"type\":\"session_meta\",\"payload\":{}}\n",
        )
        .expect("write legacy thread");

        let mut preferred = HashMap::new();
        preferred.insert(
            "identity-1/thread-legacy".to_string(),
            "2026-10-02T08:00:00+08:00".to_string(),
        );
        let store = RolloutStore::new(root.path().to_path_buf());
        let migration = store
            .plan_layout_migration(&preferred)
            .expect("plan migration")
            .expect("migration exists");
        assert_eq!(
            migration.moves[0].new,
            "identity-1/2026/10/02/thread-legacy.jsonl"
        );
    }
}
