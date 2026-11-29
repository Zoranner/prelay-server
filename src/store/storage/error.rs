use prelay_protocol::ProtocolErrorCode;

use crate::error::AppError;

use super::StorageError;

impl From<StorageError> for AppError {
    fn from(error: StorageError) -> Self {
        match error {
            StorageError::Recording(message) => Self::RecordingUnavailable(message),
            error if error.code() == ProtocolErrorCode::Internal => {
                Self::Internal(anyhow::Error::new(error))
            }
            error => Self::Protocol {
                code: error.code(),
                message: error.to_string(),
            },
        }
    }
}
