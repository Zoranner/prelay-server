use std::collections::HashSet;

use crate::{domain::activity::rollout::RolloutError, store::storage::StorageError};

use super::ActivityStore;

/// 一次布局对账的结果。
struct ReconcileOutcome {
    relocated: u64,
    removed: u64,
    skipped_identities: usize,
}

impl ActivityStore {
    /// 把旧的扁平线程文件迁移到 `identity/YYYY/MM/DD/`。
    ///
    /// 文件移动完成后才更新数据库路径；进程在任意一步中断时，启动清单会保留下来，
    /// 下一次启动可以继续完成移动和路径更新。对账找不到正文文件的索引行直接删除，
    /// 布局标记只表示迁移已经执行，不会被已经删掉的历史文件永久卡住。
    pub async fn migrate_rollout_layout(&self) -> Result<u64, StorageError> {
        let marker = self.storage.rollout_layout_migrated().await?;
        let preferred_dates = if marker {
            std::collections::HashMap::new()
        } else {
            self.storage.earliest_rollout_dates().await?
        };
        let migration = if let Some(pending) = self
            .rollouts
            .load_pending_layout_migration()
            .map_err(rollout_error)?
        {
            Some(pending)
        } else {
            let plan = self
                .rollouts
                .plan_layout_migration(&preferred_dates)
                .map_err(rollout_error)?;
            if let Some(plan) = plan {
                self.rollouts
                    .persist_layout_migration(&plan)
                    .map_err(rollout_error)?;
                Some(plan)
            } else {
                None
            }
        };
        let mut moved = 0;
        if let Some(migration) = migration {
            tracing::info!(
                moves = migration.moves.len(),
                indexes = migration.indexes.len(),
                "applying rollout layout migration"
            );
            self.rollouts
                .apply_layout_migration(&migration)
                .map_err(rollout_error)?;
            let updates = migration
                .moves
                .iter()
                .map(|mapping| (mapping.old.clone(), mapping.new.clone()))
                .collect::<Vec<_>>();
            self.storage.update_rollout_paths(&updates).await?;
            self.rollouts
                .clear_layout_migration()
                .map_err(rollout_error)?;
            moved = migration.moves.len() as u64;
        }
        let (reconciled, removed, skipped_identities) = if marker {
            (0, 0, 0)
        } else {
            let outcome = self.reconcile_rollout_paths().await?;
            if outcome.skipped_identities == 0 {
                self.storage.mark_rollout_layout_migrated().await?;
            } else {
                tracing::warn!(
                    skipped_identities = outcome.skipped_identities,
                    "rollout layout reconciliation skipped identities without a directory; will retry next startup"
                );
            }
            (
                outcome.relocated,
                outcome.removed,
                outcome.skipped_identities,
            )
        };
        tracing::info!(
            moved,
            reconciled,
            removed,
            skipped_identities,
            "rollout layout migration completed"
        );
        Ok(moved + reconciled)
    }

    async fn reconcile_rollout_paths(&self) -> Result<ReconcileOutcome, StorageError> {
        let threads = self.storage.list_rollout_thread_paths().await?;
        let untracked = self.storage.list_untracked_rollout_paths().await?;
        let mut updates = Vec::new();
        let mut obsolete = Vec::new();
        let mut skipped = HashSet::new();
        for thread in threads {
            for path in &thread.paths {
                if self.rollouts.path_exists(path) {
                    continue;
                }
                let file_name = path.rsplit('/').next().unwrap_or_default();
                match self.rollouts.locate_thread_file(
                    &thread.identity_id,
                    &thread.thread_id,
                    file_name,
                ) {
                    Ok(Some(candidate)) => updates.push((path.clone(), candidate)),
                    // 主文件不在但 `.recovered` 分段还在时正文仍可读，不能删索引。
                    Ok(None)
                        if self
                            .rollouts
                            .thread_content_exists(&thread.identity_id, &thread.thread_id) => {}
                    Ok(None) | Err(RolloutError::InvalidPath(_)) => {
                        self.queue_missing(&mut obsolete, &mut skipped, &thread.identity_id, path)
                    }
                    Err(error) => return Err(rollout_error(error)),
                }
            }
        }
        // 旧活动行可能没有 thread_id，只剩数据库里的扁平路径。文件被搬到日期目录时
        // 按文件名再定位一次；仍然找不到就作为失效索引删除。
        for (identity_id, path) in untracked {
            if self.rollouts.path_exists(&path) {
                continue;
            }
            let file_name = path.rsplit('/').next().unwrap_or_default();
            if file_name.is_empty() {
                self.queue_missing(&mut obsolete, &mut skipped, &identity_id, &path);
                continue;
            }
            match self
                .rollouts
                .locate_thread_file_by_name(&identity_id, file_name)
            {
                Ok(Some(candidate)) => updates.push((path, candidate)),
                Ok(None) => self.queue_missing(&mut obsolete, &mut skipped, &identity_id, &path),
                Err(error) => return Err(rollout_error(error)),
            }
        }
        self.storage.update_rollout_paths(&updates).await?;
        let removed = self.storage.delete_activity_rollouts(&obsolete).await?;
        Ok(ReconcileOutcome {
            relocated: updates.len() as u64,
            removed,
            skipped_identities: skipped.len(),
        })
    }

    /// 正文文件已经不存在时丢弃索引行。身份目录本身不存在说明目录或卷没挂好，
    /// 这时删除会把整批索引误当垃圾清掉，留给下一次启动重试。
    fn queue_missing(
        &self,
        obsolete: &mut Vec<(String, String)>,
        skipped: &mut HashSet<String>,
        identity_id: &str,
        path: &str,
    ) {
        if self.rollouts.identity_dir_exists(identity_id) {
            obsolete.push((identity_id.to_string(), path.to_string()));
        } else {
            skipped.insert(identity_id.to_string());
        }
    }
}

fn rollout_error(error: RolloutError) -> StorageError {
    StorageError::Rollout(error.to_string())
}

#[cfg(test)]
mod tests;
