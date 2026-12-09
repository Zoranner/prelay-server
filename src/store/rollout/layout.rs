use std::{
    collections::HashMap,
    fs, io,
    path::{Path, PathBuf},
};

use chrono::{DateTime, FixedOffset, NaiveDate, Utc};

use super::{
    read::{recovered_thread_path, MAX_RECOVERED_SEGMENTS},
    support::is_safe_path_segment,
    RolloutStore,
};
use crate::domain::activity::rollout::RolloutError;

const ACTIVITY_TIMEZONE_OFFSET_SECONDS: i32 = 8 * 60 * 60;

/// 线程首次创建日期所在的目录。
///
/// 目录只由创建时间决定，后续续写即使跨天也不会移动到新的日期目录。
pub(super) fn thread_day_path(identity_id: &str, thread_id: &str, created_at: &str) -> String {
    let date = local_date(created_at).unwrap_or_else(current_local_date);
    format!(
        "{identity_id}/{}/{thread_id}.jsonl",
        date.format("%Y/%m/%d")
    )
}

pub(super) fn local_date(created_at: &str) -> Option<NaiveDate> {
    DateTime::parse_from_rfc3339(created_at)
        .ok()
        .map(|time| time.with_timezone(&activity_offset()).date_naive())
}

pub(super) fn date_from_system_time(time: std::time::SystemTime) -> NaiveDate {
    DateTime::<Utc>::from(time)
        .with_timezone(&activity_offset())
        .date_naive()
}

fn current_local_date() -> NaiveDate {
    Utc::now().with_timezone(&activity_offset()).date_naive()
}

fn activity_offset() -> FixedOffset {
    FixedOffset::east_opt(ACTIVITY_TIMEZONE_OFFSET_SECONDS).expect("valid +08:00 offset")
}

/// 从线程文件路径得到逻辑线程路径。
///
/// 主文件、`.recovered.jsonl` 和 `.recovered-N.jsonl` 都归一到同一个
/// `<thread>.jsonl` 路径，索引和路径缓存都以它为准。
pub(super) fn thread_base_relative(relative_path: &str) -> Option<String> {
    let (directory, file) = relative_path.rsplit_once('/')?;
    let thread_id = thread_id_from_file(file)?;
    Some(format!("{directory}/{thread_id}.jsonl"))
}

pub(super) fn thread_id_from_file(file: &str) -> Option<String> {
    let stem = file.strip_suffix(".jsonl")?;
    let thread_id = if let Some(thread_id) = stem.strip_suffix(".recovered") {
        thread_id
    } else if let Some((thread_id, segment)) = stem.rsplit_once(".recovered-") {
        if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        thread_id
    } else {
        stem
    };
    (!thread_id.is_empty()).then(|| thread_id.to_string())
}

impl RolloutStore {
    /// 查找线程实际所在的主文件路径。未迁移的旧文件和新日期目录都由扫描发现。
    pub(super) fn locate_thread_base(
        &self,
        identity_id: &str,
        thread_id: &str,
    ) -> Result<Option<String>, RolloutError> {
        if !is_safe_path_segment(identity_id) || !is_safe_path_segment(thread_id) {
            return Err(RolloutError::InvalidPath(format!(
                "identity or thread id is not a safe path segment: {identity_id}/{thread_id}"
            )));
        }
        let key = thread_key(identity_id, thread_id);
        if let Some(base) = self.thread_base(&key) {
            if self.thread_files_exist(&base) {
                return Ok(Some(base));
            }
            self.remove_thread_base(&key);
        }

        self.ensure_identity_scanned(identity_id)?;

        let Some(base) = self.thread_base(&key) else {
            return Ok(None);
        };
        if self.thread_files_exist(&base) {
            Ok(Some(base))
        } else {
            self.remove_thread_base(&key);
            Ok(None)
        }
    }

    /// 在线程实际所在目录中定位具体文件；主文件缺失时退回同一个线程的基础文件。
    pub(crate) fn locate_thread_file(
        &self,
        identity_id: &str,
        thread_id: &str,
        file_name: &str,
    ) -> Result<Option<String>, RolloutError> {
        let Some(base) = self.locate_thread_base(identity_id, thread_id)? else {
            return Ok(None);
        };
        let Some((directory, _)) = base.rsplit_once('/') else {
            return Ok(None);
        };
        let candidate = format!("{directory}/{file_name}");
        if self.path_exists(&candidate) {
            Ok(Some(candidate))
        } else if self.path_exists(&base) {
            Ok(Some(base))
        } else {
            Ok(None)
        }
    }

    /// 线程是否存在可读内容，主文件或 `.recovered` 分段任一存在即成立。
    pub(crate) fn thread_content_exists(&self, identity_id: &str, thread_id: &str) -> bool {
        self.locate_thread_base(identity_id, thread_id)
            .ok()
            .flatten()
            .is_some()
    }

    pub(crate) fn locate_thread_file_by_name(
        &self,
        identity_id: &str,
        file_name: &str,
    ) -> Result<Option<String>, RolloutError> {
        let Some(thread_id) = thread_id_from_file(file_name) else {
            return Ok(None);
        };
        if !is_safe_path_segment(&thread_id) {
            return Ok(None);
        }
        self.locate_thread_file(identity_id, &thread_id, file_name)
    }

    pub(super) fn record_thread_base(
        &self,
        identity_id: &str,
        thread_id: &str,
        base_relative: &str,
    ) {
        self.thread_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                thread_key(identity_id, thread_id),
                base_relative.to_string(),
            );
    }

    pub(super) fn forget_thread_bases(&self, relative_paths: &[String]) {
        let bases = relative_paths
            .iter()
            .filter_map(|path| thread_base_relative(path))
            .collect::<std::collections::HashSet<_>>();
        if bases.is_empty() {
            return;
        }
        self.thread_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .retain(|_, base| !bases.contains(base));
    }

    pub(super) fn clear_thread_locations(&self) {
        self.thread_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        self.scanned_identities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
    }

    fn thread_base(&self, key: &str) -> Option<String> {
        self.thread_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(key)
            .cloned()
    }

    fn remove_thread_base(&self, key: &str) {
        self.thread_paths
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(key);
    }

    fn ensure_identity_scanned(&self, identity_id: &str) -> Result<(), RolloutError> {
        let already_scanned = self
            .scanned_identities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .contains(identity_id);
        if already_scanned {
            return Ok(());
        }

        let discovered = self.scan_identity_threads(identity_id)?;
        {
            let mut paths = self
                .thread_paths
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (thread_id, base) in discovered {
                paths
                    .entry(thread_key(identity_id, &thread_id))
                    .or_insert(base);
            }
        }
        self.scanned_identities
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(identity_id.to_string());
        Ok(())
    }

    fn scan_identity_threads(
        &self,
        identity_id: &str,
    ) -> Result<HashMap<String, String>, RolloutError> {
        let identity_root = self.root.join(identity_id);
        let mut files = Vec::new();
        collect_jsonl_files(&identity_root, &mut files)?;

        let mut bases = HashMap::new();
        for path in files {
            let Ok(relative) = path.strip_prefix(&self.root) else {
                continue;
            };
            let relative = relative.to_string_lossy().replace('\\', "/");
            let Some(file) = relative.rsplit('/').next() else {
                continue;
            };
            let Some(thread_id) = thread_id_from_file(file) else {
                continue;
            };
            if !is_safe_path_segment(&thread_id) {
                continue;
            }
            let Some(base) = thread_base_relative(&relative) else {
                continue;
            };
            let is_base = file == format!("{thread_id}.jsonl");
            if is_base {
                bases.insert(thread_id, base);
            } else {
                bases.entry(thread_id).or_insert(base);
            }
        }
        Ok(bases)
    }

    fn thread_files_exist(&self, base_relative: &str) -> bool {
        if self
            .checked_absolute_path(base_relative)
            .is_ok_and(|path| path.is_file())
        {
            return true;
        }
        (1..=MAX_RECOVERED_SEGMENTS).any(|index| {
            self.checked_absolute_path(&recovered_thread_path(base_relative, index))
                .is_ok_and(|path| path.is_file())
        })
    }
}

fn thread_key(identity_id: &str, thread_id: &str) -> String {
    format!("{identity_id}/{thread_id}")
}

fn collect_jsonl_files(dir: &Path, files: &mut Vec<PathBuf>) -> Result<(), RolloutError> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    for entry in entries {
        let entry = entry?;
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            collect_jsonl_files(&entry.path(), files)?;
        } else if file_type.is_file()
            && entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.ends_with(".jsonl"))
        {
            files.push(entry.path());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{local_date, thread_base_relative, thread_day_path, thread_id_from_file};

    #[test]
    fn uses_the_first_creation_day_in_activity_timezone() {
        assert_eq!(
            thread_day_path("identity-1", "thread-1", "2026-12-03T17:30:00.000+00:00"),
            "identity-1/2026/12/04/thread-1.jsonl"
        );
        assert_eq!(
            thread_day_path("identity-1", "thread-1", "2026-12-04T23:59:59.999+08:00"),
            "identity-1/2026/12/04/thread-1.jsonl"
        );
        assert_eq!(
            local_date("2026-12-04T00:00:00+08:00"),
            local_date("2026-12-03T16:00:00+00:00")
        );
    }

    #[test]
    fn recognizes_base_and_recovered_thread_files() {
        assert_eq!(
            thread_id_from_file("thread-1.jsonl").as_deref(),
            Some("thread-1")
        );
        assert_eq!(
            thread_id_from_file("thread-1.recovered.jsonl").as_deref(),
            Some("thread-1")
        );
        assert_eq!(
            thread_id_from_file("thread-1.recovered-10.jsonl").as_deref(),
            Some("thread-1")
        );
        assert_eq!(thread_id_from_file("thread-1.txt"), None);
        assert_eq!(
            thread_base_relative("identity-1/2026/12/04/thread-1.recovered.jsonl").as_deref(),
            Some("identity-1/2026/12/04/thread-1.jsonl")
        );
        assert_eq!(
            thread_base_relative("identity-1/thread-1.jsonl").as_deref(),
            Some("identity-1/thread-1.jsonl")
        );
    }
}
