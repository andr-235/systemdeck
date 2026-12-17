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
