use serde_json::Value;

use crate::ipc::wrapper::HandlerError;

pub fn parse_request<T>(value: Value, validation_message: &'static str) -> Result<T, HandlerError>
where
    T: serde::de::DeserializeOwned,
{
    // Serde also accepts structs from JSON sequences; IPC payloads are objects only.
    if !value.is_object() {
        return Err(HandlerError::validation(validation_message));
    }
    serde_json::from_value(value).map_err(|_| HandlerError::validation(validation_message))
}

/// Electron parity (`assertNoPayload`): absent or null request is accepted,
/// any other payload is rejected as a validation error.
pub fn assert_no_payload(
    request: Option<Value>,
    validation_message: &'static str,
) -> Result<(), HandlerError> {
    if matches!(request, None | Some(Value::Null)) {
        Ok(())
    } else {
        Err(HandlerError::validation(validation_message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::wrapper::HandlerError;
    use serde_json::json;

    #[test]
    fn no_payload_accepts_absent_and_null_but_rejects_values() {
        assert!(assert_no_payload(None, "Invalid payload").is_ok());
        assert!(assert_no_payload(Some(Value::Null), "Invalid payload").is_ok());
        let error = assert_no_payload(Some(json!({ "x": 1 })), "Invalid payload").unwrap_err();
        assert!(matches!(error, HandlerError::Ipc(_)));
        assert!(
            parse_request::<serde_json::Map<String, Value>>(json!({}), "Invalid payload").is_ok()
        );
    }
}
