use std::any::Any;

/** Extracts a panic payload message; full detail is only used for Application Log. */
pub fn payload_message(payload: Box<dyn Any + Send>, fallback: &str) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        fallback.to_owned()
    }
}
