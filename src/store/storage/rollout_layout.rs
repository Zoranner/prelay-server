use std::collections::HashMap;

use sea_orm::{ConnectionTrait, DbBackend, Statement};

use super::{Storage, StorageError};

const ROLLOUT_LAYOUT_MARKER: &str = "activity_rollout_date_layout_v1";

#[derive(Debug, Clone)]
pub(crate) struct RolloutThreadPaths {
    pub(crate) identity_id: String,
    pub(crate) thread_id: String,
    pub(crate) created_at: String,
    pub(crate) paths: Vec<String>,
}

impl Storage {
    pub(crate) async fn rollout_layout_migrated(&self) -> Result<bool, StorageError> {
        let row = self
            .db
            .query_one_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "SELECT 1 FROM prelay_schema_migrations WHERE version = $1",
                [ROLLOUT_LAYOUT_MARKER.into()],
            ))
            .await?;
        Ok(row.is_some())
    }

    pub(crate) async fn mark_rollout_layout_migrated(&self) -> Result<(), StorageError> {
        self.db
            .execute_raw(Statement::from_sql_and_values(
                DbBackend::Postgres,
                "INSERT INTO prelay_schema_migrations (version) VALUES ($1) \
                 ON CONFLICT (version) DO NOTHING",
                [ROLLOUT_LAYOUT_MARKER.into()],
            ))
            .await?;
        Ok(())
    }

    pub(crate) async fn list_rollout_thread_paths(
        &self,
    ) -> Result<Vec<RolloutThreadPaths>, StorageError> {
        let rows = self
            .db
            .query_all_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT identity_id, thread_id, MIN(created_at) AS created_at, \
                 array_to_json(array_agg(DISTINCT rollout_path))::text AS paths \
                 FROM activity_rollouts WHERE thread_id <> '' \
                 GROUP BY identity_id, thread_id ORDER BY identity_id, thread_id"
                    .to_owned(),
            ))
            .await?;
        let mut threads = Vec::with_capacity(rows.len());
        for row in rows {
            let paths = row.try_get::<String>("", "paths")?;
            threads.push(RolloutThreadPaths {
                identity_id: row.try_get("", "identity_id")?,
                thread_id: row.try_get("", "thread_id")?,
                created_at: row.try_get("", "created_at")?,
                paths: serde_json::from_str(&paths)?,
            });
        }
        Ok(threads)
    }

    pub(crate) async fn earliest_rollout_dates(
        &self,
    ) -> Result<HashMap<String, String>, StorageError> {
        Ok(self
            .list_rollout_thread_paths()
            .await?
            .into_iter()
            .map(|thread| {
                (
                    format!("{}/{}", thread.identity_id, thread.thread_id),
                    thread.created_at,
                )
            })
            .collect())
    }

    pub(crate) async fn list_untracked_rollout_paths(
        &self,
    ) -> Result<Vec<(String, String)>, StorageError> {
        let rows = self
            .db
            .query_all_raw(Statement::from_string(
                DbBackend::Postgres,
                "SELECT identity_id, rollout_path \
                 FROM activity_rollouts WHERE thread_id = '' \
                 GROUP BY identity_id, rollout_path ORDER BY identity_id, rollout_path"
                    .to_owned(),
            ))
            .await?;
        let mut paths = Vec::with_capacity(rows.len());
        for row in rows {
            paths.push((
                row.try_get("", "identity_id")?,
                row.try_get("", "rollout_path")?,
            ));
        }
        Ok(paths)
    }

    /// 把旧活动记录指向迁移后的线程文件。按路径批量更新，重复执行不会产生额外变化。
    pub(crate) async fn update_rollout_paths(
        &self,
        moves: &[(String, String)],
    ) -> Result<(), StorageError> {
        for chunk in moves.chunks(500) {
            let mut sql = String::from(
                "UPDATE activity_rollouts AS a SET rollout_path = v.new_path \
                 FROM (VALUES ",
            );
            let mut values = Vec::with_capacity(chunk.len() * 2);
            for (index, (old, new)) in chunk.iter().enumerate() {
                if index > 0 {
                    sql.push(',');
                }
                let old_parameter = index * 2 + 1;
                let new_parameter = index * 2 + 2;
                sql.push_str(&format!("(${old_parameter}::text, ${new_parameter}::text)"));
                values.push(old.clone().into());
                values.push(new.clone().into());
            }
            sql.push_str(") AS v(old_path, new_path) WHERE a.rollout_path = v.old_path");
            self.db
                .execute_raw(Statement::from_sql_and_values(
                    DbBackend::Postgres,
                    sql,
                    values,
                ))
                .await?;
        }
        Ok(())
    }
}
