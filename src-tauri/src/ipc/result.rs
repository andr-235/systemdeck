use serde::ser::SerializeStruct;
use serde::{Serialize, Serializer};

pub mod codes {
    pub const UNKNOWN: &str = "UNKNOWN";
    pub const VALIDATION_FAILED: &str = "VALIDATION_FAILED";
    pub const NOT_IMPLEMENTED: &str = "NOT_IMPLEMENTED";
    pub const RATE_LIMITED: &str = "RATE_LIMITED";
    pub const INTERNAL: &str = "INTERNAL";
    pub const PROCESS_PROTECTED: &str = "PROCESS_PROTECTED";
    pub const PROCESS_NOT_FOUND: &str = "PROCESS_NOT_FOUND";
    pub const SCAN_ALREADY_ACTIVE: &str = "SCAN_ALREADY_ACTIVE";
    pub const SCAN_NOT_ACTIVE: &str = "SCAN_NOT_ACTIVE";
    pub const CLEAN_PROTECTED_PATH: &str = "CLEAN_PROTECTED_PATH";
    pub const CLEAN_OUTSIDE_RULES: &str = "CLEAN_OUTSIDE_RULES";
    pub const CLEAN_DELETE_FAILED: &str = "CLEAN_DELETE_FAILED";
    pub const CLEAN_ALREADY_ACTIVE: &str = "CLEAN_ALREADY_ACTIVE";
    pub const CLEAN_SESSION_NOT_FOUND: &str = "CLEAN_SESSION_NOT_FOUND";
    pub const CLEAN_UNKNOWN_CANDIDATE: &str = "CLEAN_UNKNOWN_CANDIDATE";
    pub const CLEAN_EMPTY_SELECTION: &str = "CLEAN_EMPTY_SELECTION";
    pub const CLEAN_ENTRY_INVALID: &str = "CLEAN_ENTRY_INVALID";
    pub const CLEAN_SHELL_UNAVAILABLE: &str = "CLEAN_SHELL_UNAVAILABLE";
    pub const CLEAN_FILE_IN_USE: &str = "CLEAN_FILE_IN_USE";
    pub const CLEAN_SIZE_UNVERIFIED: &str = "CLEAN_SIZE_UNVERIFIED";
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IpcError {
    pub code: String,
    pub message: String,
}

impl IpcError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum IpcResult<T> {
    Ok(T),
    Err(IpcError),
}

impl<T: Serialize> Serialize for IpcResult<T> {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match self {
            Self::Ok(data) => {
                let mut state = serializer.serialize_struct("IpcSuccess", 2)?;
                state.serialize_field("ok", &true)?;
                state.serialize_field("data", data)?;
                state.end()
            }
            Self::Err(error) => {
                let mut state = serializer.serialize_struct("IpcFailure", 2)?;
                state.serialize_field("ok", &false)?;
                state.serialize_field("error", error)?;
                state.end()
            }
        }
    }
}

pub fn ok<T>(data: T) -> IpcResult<T> {
    IpcResult::Ok(data)
}

pub fn err<T>(code: &str, message: impl Into<String>) -> IpcResult<T> {
    IpcResult::Err(IpcError::new(code, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serializes_success_and_failure_envelopes_like_shared_contract() {
        let success = ok(vec![1, 2]);
        assert_eq!(
            serde_json::to_string(&success).unwrap(),
            r#"{"ok":true,"data":[1,2]}"#
        );

        let void_success: IpcResult<()> = ok(());
        assert_eq!(
            serde_json::to_string(&void_success).unwrap(),
            r#"{"ok":true,"data":null}"#
        );

        let failure: IpcResult<()> = err(
            codes::VALIDATION_FAILED,
            "Invalid reportRendererError payload",
        );
        assert_eq!(
            serde_json::to_string(&failure).unwrap(),
            r#"{"ok":false,"error":{"code":"VALIDATION_FAILED","message":"Invalid reportRendererError payload"}}"#
        );

        let value = serde_json::to_value(&failure).unwrap();
        assert!(value["error"].get("stack").is_none());
    }
}
