use crate::{domain::activity::rollout::RolloutError, store::storage::StorageError};

use super::ActivityStore;

impl ActivityStore {
    /// 把旧的扁平线程文件迁移到 `identity/YYYY/MM/DD/`。
    ///
    /// 文件移动完成后才更新数据库路径；进程在任意一步中断时，启动清单会保留下来，
    /// 下一次启动可以继续完成移动和路径更新。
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
        let reconciled = if marker {
            0
        } else {
            let (reconciled, unresolved) = self.reconcile_rollout_paths().await?;
            if unresolved == 0 {
                self.storage.mark_rollout_layout_migrated().await?;
            } else {
                tracing::warn!(
                    unresolved,
                    "rollout layout reconciliation left unresolved database paths; will retry next startup"
                );
            }
            reconciled
        };
        tracing::info!(moved, reconciled, "rollout layout migration completed");
        Ok(moved + reconciled)
    }

    async fn reconcile_rollout_paths(&self) -> Result<(u64, usize), StorageError> {
        let threads = self.storage.list_rollout_thread_paths().await?;
        let untracked = self.storage.list_untracked_rollout_paths().await?;
        let mut updates = Vec::new();
        let mut unresolved = 0;
        for thread in threads {
            for path in &thread.paths {
                if self.rollouts.path_exists(path) {
                    continue;
                }
                let file_name = path.rsplit('/').next().unwrap_or_default();
                if file_name.is_empty() {
                    unresolved += 1;
                    continue;
                }
                match self.rollouts.locate_thread_file(
                    &thread.identity_id,
                    &thread.thread_id,
                    file_name,
                ) {
                    Ok(Some(candidate)) => updates.push((path.clone(), candidate)),
                    Ok(None) => {
                        tracing::warn!(
                            identity_id = %thread.identity_id,
                            thread_id = %thread.thread_id,
                            database_path = %path,
                            "could not find the rollout file for a database path"
                        );
                        unresolved += 1;
                    }
                    Err(RolloutError::InvalidPath(_)) => {
                        tracing::warn!(
                            identity_id = %thread.identity_id,
                            thread_id = %thread.thread_id,
                            database_path = %path,
                            "rollout path contains an unsafe identity or thread id"
                        );
                        unresolved += 1;
                    }
                    Err(error) => return Err(rollout_error(error)),
                }
            }
        }
        // 旧活动行可能没有 thread_id，只剩数据库里的扁平路径。迁移清单已经移动
        // 过文件时，按路径里的文件名扫描身份目录，定位文件当前所在的日期目录。
        for (identity_id, path) in untracked {
            if self.rollouts.path_exists(&path) {
                continue;
            }
            let file_name = path.rsplit('/').next().unwrap_or_default();
            if file_name.is_empty() {
                unresolved += 1;
                continue;
            }
            match self
                .rollouts
                .locate_thread_file_by_name(&identity_id, file_name)
            {
                Ok(Some(candidate)) => updates.push((path, candidate)),
                Ok(None) => {
                    tracing::warn!(
                        identity_id = %identity_id,
                        database_path = %path,
                        "could not find the rollout file for an activity without a thread id"
                    );
                    unresolved += 1;
                }
                Err(error) => return Err(rollout_error(error)),
            }
        }
        self.storage.update_rollout_paths(&updates).await?;
        Ok((updates.len() as u64, unresolved))
    }
}

fn rollout_error(error: RolloutError) -> StorageError {
    StorageError::Rollout(error.to_string())
}

#[cfg(test)]
mod tests;
