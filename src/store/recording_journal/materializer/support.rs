use std::{fs, io::Write, path::Path};

use crate::store::recording_journal::{
    frame::{CommittedBatch, Frame, FrameType},
    journal::JournalRecord,
    layout::list_segments,
    record::RecordEnvelope,
};

use super::{MaterializeError, MaterializeSink, Materializer};

pub(super) fn cleanup_applied_segments<S: MaterializeSink>(
    materializer: &Materializer<S>,
) -> Result<(), MaterializeError> {
    let Some(checkpoint) = materializer.checkpoint.as_ref() else {
        return Ok(());
    };
    let segments = list_segments(&materializer.root, &materializer.node_id)?;
    for segment in segments {
        if (segment.epoch.as_str(), segment.index)
            >= (checkpoint.epoch.as_str(), checkpoint.segment)
        {
            continue;
        }
        match fs::remove_file(&segment.path) {
            Ok(()) => tracing::debug!(
                segment = %segment.path.display(),
                "removed a fully applied recording journal segment"
            ),
            Err(error) => tracing::warn!(
                segment = %segment.path.display(),
                error = %error,
                "failed to remove an applied recording journal segment"
            ),
        }
    }
    Ok(())
}

/// 一条待隔离记录的上下文：原始记录、序号区间，以及在能解码时保留的包络。
pub(super) struct QuarantineCandidate<'a> {
    pub(super) record: &'a JournalRecord,
    pub(super) first_sequence: u64,
    pub(super) last_sequence: u64,
    pub(super) envelope: Option<&'a RecordEnvelope>,
}

pub(super) struct LogicalRecord {
    pub(super) activity_id: String,
    pub(super) kind: String,
    pub(super) parts: Vec<Vec<u8>>,
    pub(super) first_sequence: u64,
    pub(super) last_sequence: u64,
}

pub(super) fn logical_records(
    batch: &CommittedBatch,
) -> Result<Vec<LogicalRecord>, MaterializeError> {
    let mut records = Vec::new();
    let mut frames = batch.records.iter().peekable();
    while let Some(first) = frames.next() {
        if first.frame_type != FrameType::Data || first.part_index != 0 {
            return Err(MaterializeError::InvalidBatch(
                "commit batch starts in the middle of a logical record".to_string(),
            ));
        }
        let part_count = first.part_count as usize;
        if part_count == 0 {
            return Err(MaterializeError::InvalidBatch(
                "logical record has no parts".to_string(),
            ));
        }
        let mut parts = Vec::with_capacity(part_count);
        parts.push(first.payload.clone());
        let mut last_sequence = first.sequence;
        for expected_index in 1..part_count {
            let Some(frame) = frames.next() else {
                return Err(MaterializeError::InvalidBatch(format!(
                    "logical record {}:{} is missing part {expected_index}",
                    first.activity_id, first.kind
                )));
            };
            validate_part(first, frame, expected_index)?;
            if frame.sequence != first.sequence + expected_index as u64 {
                return Err(MaterializeError::InvalidBatch(
                    "logical record parts are not contiguous".to_string(),
                ));
            }
            parts.push(frame.payload.clone());
            last_sequence = frame.sequence;
        }
        records.push(LogicalRecord {
            activity_id: first.activity_id.clone(),
            kind: first.kind.clone(),
            parts,
            first_sequence: first.sequence,
            last_sequence,
        });
    }
    Ok(records)
}

fn validate_part(
    first: &Frame,
    frame: &Frame,
    expected_index: usize,
) -> Result<(), MaterializeError> {
    if frame.frame_type != FrameType::Data
        || frame.activity_id != first.activity_id
        || frame.kind != first.kind
        || frame.part_count != first.part_count
        || frame.part_index != expected_index as u32
    {
        return Err(MaterializeError::InvalidBatch(format!(
            "logical record {}:{} has inconsistent parts",
            first.activity_id, first.kind
        )));
    }
    Ok(())
}

pub(super) fn describe(
    record_kind: &str,
    activity_id: &str,
    sequence: u64,
    error: &MaterializeError,
) -> String {
    format!("{record_kind} {activity_id} at sequence {sequence}: {error}")
}

/// 包络解码失败时尽量取出身份：只有元数据仍是合法 JSON 才能归还待物化欠账。
pub(super) fn envelope_identity_id(record: &JournalRecord) -> Option<String> {
    let mut serialized = Vec::new();
    for part in &record.parts {
        serialized.extend_from_slice(part);
    }
    serde_json::from_slice::<serde_json::Value>(&serialized)
        .ok()?
        .get("identity_id")?
        .as_str()
        .map(str::to_string)
}

/// 隔离文件名只保留可打印的安全字符，避免活动标识里的分隔符影响路径。
pub(super) fn sanitize_segment(value: &str) -> String {
    value
        .chars()
        .take(64)
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect()
}

pub(super) fn write_synced(path: &Path, bytes: &[u8]) -> Result<(), MaterializeError> {
    let mut file = fs::File::create(path)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    Ok(())
}
