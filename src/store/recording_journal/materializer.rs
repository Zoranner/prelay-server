use std::{
    fmt, fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use chrono::Utc;
use futures::future::BoxFuture;

use crate::domain::activity::rollout::RolloutError;

use super::{
    checkpoint::JournalCheckpoint,
    cipher::JournalCipher,
    frame::CommittedBatch,
    journal::JournalRecord,
    layout::{open_node_id, sync_directory},
    reader::RecordingJournalReader,
    record::RecordEnvelope,
    JournalError,
};

mod support;

use support::{
    cleanup_applied_segments, describe, envelope_identity_id, logical_records, sanitize_segment,
    write_synced, QuarantineCandidate,
};

/// 单轮物化最多读取的已编码字节数。
///
/// 物化失败时会一直重试同一批记录；如果不限制单轮读取量，每轮都会把整个积压重新读入
/// 并解密一遍，积压越大越慢，最终拖垮进程。
const DEFAULT_REPLAY_BUDGET_BYTES: usize = 32 * 1024 * 1024;

/// 无法物化的记录按加密原文留档的目录，位于 journal 根目录下。
const QUARANTINE_DIR: &str = "quarantine";

#[derive(Debug)]
pub(crate) enum MaterializeError {
    Journal(JournalError),
    InvalidBatch(String),
    Blocked(String),
    Sink(String),
}

impl fmt::Display for MaterializeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Journal(error) => error.fmt(formatter),
            Self::InvalidBatch(message) => {
                write!(formatter, "invalid materialize batch: {message}")
            }
            Self::Blocked(message) => write!(formatter, "materialization blocked: {message}"),
            Self::Sink(message) => write!(formatter, "materialize sink failed: {message}"),
        }
    }
}

impl std::error::Error for MaterializeError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Journal(error) => Some(error),
            Self::InvalidBatch(_) | Self::Blocked(_) | Self::Sink(_) => None,
        }
    }
}

impl From<JournalError> for MaterializeError {
    fn from(error: JournalError) -> Self {
        Self::Journal(error)
    }
}

impl From<std::io::Error> for MaterializeError {
    fn from(error: std::io::Error) -> Self {
        Self::Journal(JournalError::Io(error))
    }
}

impl From<serde_json::Error> for MaterializeError {
    fn from(error: serde_json::Error) -> Self {
        Self::Journal(JournalError::Json(error))
    }
}

impl MaterializeError {
    /// 记录级冲突可以隔离：原始记录加密留档后继续处理后续记录，不让一条记录
    /// 拖住整个记录服务。基础设施错误（I/O、布局、批次结构）不在此列。
    pub(crate) fn is_quarantinable(&self) -> bool {
        match self {
            Self::Blocked(_) => true,
            Self::Journal(JournalError::Corrupt(_)) => true,
            Self::Journal(_) | Self::InvalidBatch(_) | Self::Sink(_) => false,
        }
    }

    /// 只有基础设施级失败才继续把健康状态置为阻断：路径冲突和单条记录损坏都
    /// 按隔离处理，重试或重启并不改变它们。
    pub(crate) fn is_blocking(&self) -> bool {
        matches!(self, Self::Journal(_) | Self::InvalidBatch(_))
    }

    /// 只有可重试的 I/O 错误才继续留在 Degraded 重试；路径冲突与序列化失败
    /// 属于记录自身无法收敛，交给隔离流程处理，不再阻断整条管线。
    pub(crate) fn from_rollout(error: RolloutError) -> Self {
        match error {
            RolloutError::Io(_) | RolloutError::PartialLine { .. } => Self::Sink(error.to_string()),
            RolloutError::Serialize(_) | RolloutError::InvalidPath(_) => {
                Self::Blocked(error.to_string())
            }
        }
    }
}

pub(crate) trait MaterializeSink: Send + Sync {
    fn apply(&self, record: RecordEnvelope) -> BoxFuture<'static, Result<(), MaterializeError>>;

    /// 记录被隔离后的收尾。默认实现什么都不做：隔离文件已经保存了原文，
    /// 这里只给具体 sink 一次把活动标记为失败、归还待物化欠账的机会。
    fn quarantine(
        &self,
        _activity_id: &str,
        _identity_id: Option<&str>,
        _reason: &str,
    ) -> BoxFuture<'static, Result<(), MaterializeError>> {
        Box::pin(async { Ok(()) })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MaterializeSummary {
    pub(crate) batches: usize,
    pub(crate) applied_records: usize,
    pub(crate) skipped_records: usize,
    pub(crate) quarantined_records: usize,
}

pub(crate) struct Materializer<S: MaterializeSink> {
    root: PathBuf,
    node_id: String,
    sink: Arc<S>,
    checkpoint: Option<JournalCheckpoint>,
    replay_budget_bytes: usize,
}

impl<S: MaterializeSink> Materializer<S> {
    pub(crate) fn open(root: impl AsRef<Path>, sink: Arc<S>) -> Result<Self, MaterializeError> {
        let root = root.as_ref();
        let node_id = open_node_id(root)?;
        let checkpoint = JournalCheckpoint::load(root, &node_id)?;
        Ok(Self {
            root: root.to_path_buf(),
            node_id,
            sink,
            checkpoint,
            replay_budget_bytes: DEFAULT_REPLAY_BUDGET_BYTES,
        })
    }

    #[cfg(test)]
    pub(crate) fn set_replay_budget(&mut self, bytes: usize) {
        self.replay_budget_bytes = bytes.max(1);
    }

    pub(crate) async fn replay_all(
        &mut self,
        cipher: &JournalCipher,
    ) -> Result<MaterializeSummary, MaterializeError> {
        let batches = RecordingJournalReader::read_committed_after_bounded(
            &self.root,
            cipher,
            self.checkpoint.as_ref(),
            self.replay_budget_bytes,
        )?;
        match self.apply_batches(&batches, cipher).await {
            Ok(summary) => {
                cleanup_applied_segments(self)?;
                Ok(summary)
            }
            Err(error) => {
                // 本轮已经推进的批次必须立刻回收，否则物化失败期间磁盘只增不减。
                if let Err(cleanup_error) = cleanup_applied_segments(self) {
                    tracing::warn!(
                        error = %cleanup_error,
                        "failed to reclaim applied journal segments after a materialize failure"
                    );
                }
                Err(error)
            }
        }
    }

    pub(crate) async fn apply_batches(
        &mut self,
        batches: &[CommittedBatch],
        cipher: &JournalCipher,
    ) -> Result<MaterializeSummary, MaterializeError> {
        let mut summary = MaterializeSummary::default();
        for batch in batches {
            let (applied, skipped, quarantined) = self.apply_batch(batch, cipher).await?;
            summary.batches += 1;
            summary.applied_records += applied;
            summary.skipped_records += skipped;
            summary.quarantined_records += quarantined;
            if applied > 0 || quarantined > 0 {
                self.save_checkpoint(batch)?;
            }
        }
        Ok(summary)
    }

    #[cfg(test)]
    pub(crate) fn checkpoint(&self) -> Option<&JournalCheckpoint> {
        self.checkpoint.as_ref()
    }

    pub(crate) fn last_applied_sequence(&self) -> u64 {
        self.checkpoint
            .as_ref()
            .map_or(0, |checkpoint| checkpoint.last_applied_sequence)
    }

    async fn apply_batch(
        &mut self,
        batch: &CommittedBatch,
        cipher: &JournalCipher,
    ) -> Result<(usize, usize, usize), MaterializeError> {
        let records = logical_records(batch)?;
        let mut applied = 0;
        let mut skipped = 0;
        let mut quarantined = 0;
        let mut last_applied_sequence = self.last_applied_sequence();
        for record in records {
            if record.last_sequence <= last_applied_sequence {
                skipped += 1;
                continue;
            }
            if record.first_sequence <= last_applied_sequence {
                return Err(MaterializeError::InvalidBatch(format!(
                    "checkpoint splits logical record at sequence {}",
                    record.first_sequence
                )));
            }
            let record_kind = record.kind.clone();
            let record_activity = record.activity_id.clone();
            let record_sequence = record.first_sequence;
            let record_last_sequence = record.last_sequence;
            let journal_record = JournalRecord::new(record.activity_id, record.kind, record.parts);
            let envelope = match journal_record.decode_envelope() {
                Ok(envelope) => envelope,
                Err(error) => {
                    let error = MaterializeError::Journal(error);
                    if !error.is_quarantinable() {
                        return Err(error);
                    }
                    self.quarantine(
                        cipher,
                        batch,
                        &QuarantineCandidate {
                            record: &journal_record,
                            first_sequence: record_sequence,
                            last_sequence: record_last_sequence,
                            envelope: None,
                        },
                        &error.to_string(),
                    )?;
                    let identity_id = envelope_identity_id(&journal_record);
                    self.record_quarantine_summary(
                        &journal_record,
                        identity_id.as_deref(),
                        &error.to_string(),
                    )
                    .await;
                    tracing::error!(
                        record_kind = %record_kind,
                        activity_id = %record_activity,
                        sequence = record_sequence,
                        error = %error,
                        "quarantined an undecodable recording journal record"
                    );
                    last_applied_sequence = record.last_sequence;
                    quarantined += 1;
                    continue;
                }
            };
            match self.sink.apply(envelope.clone()).await {
                Ok(()) => {
                    last_applied_sequence = record.last_sequence;
                    applied += 1;
                }
                Err(error) if error.is_quarantinable() => {
                    let message = describe(&record_kind, &record_activity, record_sequence, &error);
                    self.quarantine(
                        cipher,
                        batch,
                        &QuarantineCandidate {
                            record: &journal_record,
                            first_sequence: record_sequence,
                            last_sequence: record_last_sequence,
                            envelope: Some(&envelope),
                        },
                        &message,
                    )?;
                    self.record_quarantine_summary(
                        &journal_record,
                        Some(envelope.identity_id.as_str()),
                        &message,
                    )
                    .await;
                    tracing::error!(
                        record_kind = %record_kind,
                        activity_id = %record_activity,
                        sequence = record_sequence,
                        error = %error,
                        "quarantined a recording journal record that does not match its thread"
                    );
                    last_applied_sequence = record.last_sequence;
                    quarantined += 1;
                }
                Err(error) => {
                    return Err(match error {
                        MaterializeError::Sink(message) => MaterializeError::Sink(format!(
                        "{record_kind} {record_activity} at sequence {record_sequence}: {message}"
                    )),
                        other => other,
                    })
                }
            }
        }
        if applied > 0 || quarantined > 0 {
            self.checkpoint = Some(JournalCheckpoint {
                node_id: self.node_id.clone(),
                epoch: batch.position.epoch.clone(),
                segment: batch.position.segment,
                offset: batch.position.offset,
                last_applied_sequence,
                updated_at: Utc::now().to_rfc3339(),
            });
        }
        Ok((applied, skipped, quarantined))
    }

    fn save_checkpoint(&mut self, batch: &CommittedBatch) -> Result<(), MaterializeError> {
        let Some(checkpoint) = self.checkpoint.as_ref() else {
            return Ok(());
        };
        let checkpoint = JournalCheckpoint {
            node_id: checkpoint.node_id.clone(),
            epoch: batch.position.epoch.clone(),
            segment: batch.position.segment,
            offset: batch.position.offset,
            last_applied_sequence: checkpoint.last_applied_sequence,
            updated_at: Utc::now().to_rfc3339(),
        };
        checkpoint.save(&self.root)?;
        self.checkpoint = Some(checkpoint);
        Ok(())
    }

    /// 把无法物化的记录按加密原文留档，再让 checkpoint 越过它。
    ///
    /// 记录原文以 journal 同一把密钥封装，附带不含正文的元数据，便于修复后重放；
    /// 这样记录服务不会因为单条冲突停摆，也不会把明文正文写到隔离目录。
    fn quarantine(
        &self,
        cipher: &JournalCipher,
        batch: &CommittedBatch,
        candidate: &QuarantineCandidate<'_>,
        error: &str,
    ) -> Result<(), MaterializeError> {
        let QuarantineCandidate {
            record,
            first_sequence,
            last_sequence,
            envelope,
        } = candidate;
        let directory = self.root.join(QUARANTINE_DIR);
        fs::create_dir_all(&directory)?;
        let stem = format!(
            "{}-{:06}-{:012}-{}-{}-{:012}",
            sanitize_segment(&batch.position.epoch),
            batch.position.segment,
            batch.position.offset,
            sanitize_segment(&record.activity_id),
            sanitize_segment(&record.kind),
            first_sequence,
        );
        let aad = format!(
            "prelay-recording-quarantine:{}:{}:{}:{}",
            batch.position.epoch, batch.position.segment, batch.position.offset, first_sequence
        );
        let mut plaintext = Vec::new();
        for part in &record.parts {
            plaintext.extend_from_slice(part);
        }
        let sealed = cipher.seal(&plaintext, aad.as_bytes())?;
        let mut sealed_bytes = Vec::with_capacity(sealed.nonce.len() + sealed.ciphertext.len());
        sealed_bytes.extend_from_slice(&sealed.nonce);
        sealed_bytes.extend_from_slice(&sealed.ciphertext);
        write_synced(&directory.join(format!("{stem}.sealed")), &sealed_bytes)?;
        let metadata = serde_json::json!({
            "activity_id": record.activity_id,
            "record_kind": record.kind,
            "identity_id": envelope.map(|envelope| envelope.identity_id.as_str()),
            "record_id": envelope.map(|envelope| envelope.record_id.as_str()),
            "first_sequence": first_sequence,
            "last_sequence": last_sequence,
            "epoch": batch.position.epoch,
            "segment": batch.position.segment,
            "offset": batch.position.offset,
            "quarantined_at": Utc::now().to_rfc3339(),
            "error": error,
        });
        write_synced(
            &directory.join(format!("{stem}.json")),
            &serde_json::to_vec_pretty(&metadata)?,
        )?;
        // 目录项必须落盘，否则掉电后 checkpoint 已经越过这条记录，隔离文件却不存在。
        sync_directory(&directory)?;
        Ok(())
    }

    /// 隔离后的收尾是尽力而为：隔离文件已经落盘，sink 失败只记录告警，
    /// 下次启动恢复仍会把活动收口成 partial。
    async fn record_quarantine_summary(
        &self,
        record: &JournalRecord,
        identity_id: Option<&str>,
        reason: &str,
    ) {
        if let Err(error) = self
            .sink
            .quarantine(&record.activity_id, identity_id, reason)
            .await
        {
            tracing::warn!(
                activity_id = %record.activity_id,
                error = %error,
                "failed to record the state of a quarantined activity"
            );
        }
    }
}
