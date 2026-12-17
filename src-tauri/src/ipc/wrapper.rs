use std::any::Any;
use std::backtrace::Backtrace;
use std::future::Future;
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::task::{Context, Poll};

use serde_json::json;

use crate::ipc::result::{IpcError, IpcResult, codes, err, ok};
use crate::ipc::state::AppState;

#[derive(Debug)]
pub enum HandlerError {
    Ipc(IpcError),
    Internal { detail: String, stack: String },
}

impl HandlerError {
    pub fn validation(message: impl Into<String>) -> Self {
        Self::Ipc(IpcError::new(codes::VALIDATION_FAILED, message))
    }

    pub fn ipc(code: &str, message: impl Into<String>) -> Self {
        Self::Ipc(IpcError::new(code, message))
    }

    pub fn internal(detail: impl Into<String>) -> Self {
        Self::Internal {
            detail: detail.into(),
            stack: Backtrace::force_capture().to_string(),
        }
    }
}

type HandlerOutcome<T> = Result<Result<T, HandlerError>, Box<dyn Any + Send>>;

fn panic_message(payload: Box<dyn Any + Send>) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

fn finish_handler<T>(command: &str, state: &AppState, outcome: HandlerOutcome<T>) -> IpcResult<T> {
    match outcome {
        Ok(Ok(data)) => {
            state
                .logger()
                .debug("ipc", &format!("ipc success: {command}"), None);
            ok(data)
        }
        Ok(Err(HandlerError::Ipc(error))) => {
            state.logger().error(
                "ipc",
                &format!("ipc failure: {command}"),
                Some(&json!({ "error": &error })),
            );
            let IpcError { code, message } = error;
            err(&code, message)
        }
        Ok(Err(HandlerError::Internal { detail, stack })) => {
            state.logger().error(
                "ipc",
                &format!("ipc failure: {command}"),
                Some(&json!({ "error": detail, "stack": stack })),
            );
            err(codes::INTERNAL, "Internal error")
        }
        Err(payload) => {
            let detail = panic_message(payload);
            let stack = Backtrace::force_capture().to_string();
            state.logger().error(
                "ipc",
                &format!("ipc panic: {command}"),
                Some(&json!({ "error": detail, "stack": stack })),
            );
            err(codes::INTERNAL, "Internal error")
        }
    }
}

pub fn with_safe_handler<T, F>(command: &str, state: &AppState, handler: F) -> IpcResult<T>
where
    F: FnOnce() -> Result<T, HandlerError>,
{
    if !state.allow_request(command) {
        state
            .logger()
            .warn("ipc", &format!("rate limited: {command}"), None);
        return err(codes::RATE_LIMITED, "Too many requests");
    }
    let outcome = panic::catch_unwind(AssertUnwindSafe(handler));
    finish_handler(command, state, outcome)
}

struct CatchUnwind<F: Future>(Pin<Box<F>>);

impl<F: Future> Future for CatchUnwind<F> {
    type Output = Result<F::Output, Box<dyn Any + Send>>;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let mut inner = self.get_mut().0.as_mut();
        match panic::catch_unwind(AssertUnwindSafe(|| inner.as_mut().poll(cx))) {
            Ok(Poll::Ready(output)) => Poll::Ready(Ok(output)),
            Ok(Poll::Pending) => Poll::Pending,
            Err(payload) => Poll::Ready(Err(payload)),
        }
    }
}

pub async fn with_safe_handler_async<T, F, Fut>(
    command: &str,
    state: &AppState,
    handler: F,
) -> IpcResult<T>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<T, HandlerError>>,
{
    if !state.allow_request(command) {
        state
            .logger()
            .warn("ipc", &format!("rate limited: {command}"), None);
        return err(codes::RATE_LIMITED, "Too many requests");
    }
    let outcome = CatchUnwind(Box::pin(handler())).await;
    finish_handler(command, state, outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;
    use std::path::{Path, PathBuf};

    fn test_state() -> (AppState, PathBuf) {
        let (logger, path) = test_support::temp_logger("ipc-test");
        (AppState::new(logger), path)
    }

    fn read_log(path: &Path) -> String {
        fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn success_returns_ok_envelope_and_logs_success() {
        let (state, path) = test_state();
        let result = with_safe_handler("test_cmd", &state, || Ok(serde_json::json!({ "x": 1 })));
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":true,"data":{"x":1}}"#
        );
        assert!(read_log(&path).contains("ipc success: test_cmd"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn validation_error_is_returned_to_ipc() {
        let (state, path) = test_state();
        let result: IpcResult<()> = with_safe_handler("test_cmd", &state, || {
            Err(HandlerError::validation("Invalid payload"))
        });
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":false,"error":{"code":"VALIDATION_FAILED","message":"Invalid payload"}}"#
        );
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn internal_error_hides_details_from_ipc_but_logs_them_with_stack() {
        let (state, path) = test_state();
        let result: IpcResult<()> = with_safe_handler("test_cmd", &state, || {
            Err(HandlerError::internal("secret detail"))
        });
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":false,"error":{"code":"INTERNAL","message":"Internal error"}}"#
        );
        let log = read_log(&path);
        assert!(log.contains("secret detail"));
        assert!(log.contains("\"stack\""));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn panic_returns_safe_internal_error_and_logs_detail_with_stack() {
        let (state, path) = test_state();
        let result: IpcResult<()> = with_safe_handler("test_cmd", &state, || {
            panic!("boom panic detail");
        });
        assert_eq!(
            serde_json::to_string(&result).unwrap(),
            r#"{"ok":false,"error":{"code":"INTERNAL","message":"Internal error"}}"#
        );
        let log = read_log(&path);
        assert!(log.contains("ipc panic: test_cmd"));
        assert!(log.contains("boom panic detail"));
        assert!(log.contains("\"stack\""));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn wrapper_returns_rate_limited_on_21st_request() {
        let (state, path) = test_state();
        for _ in 0..20 {
            let result: IpcResult<()> = with_safe_handler("rate_cmd", &state, || Ok(()));
            assert!(matches!(result, IpcResult::Ok(())));
        }
        let limited: IpcResult<()> = with_safe_handler("rate_cmd", &state, || Ok(()));
        assert_eq!(
            serde_json::to_string(&limited).unwrap(),
            r#"{"ok":false,"error":{"code":"RATE_LIMITED","message":"Too many requests"}}"#
        );
        assert!(read_log(&path).contains("rate limited: rate_cmd"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    fn block_on<F: Future>(future: F) -> F::Output {
        let waker = std::task::Waker::noop();
        let mut context = Context::from_waker(waker);
        let mut future = std::pin::pin!(future);
        loop {
            match future.as_mut().poll(&mut context) {
                Poll::Ready(output) => return output,
                Poll::Pending => std::thread::yield_now(),
            }
        }
    }

    #[test]
    fn async_handler_supports_success_and_catches_panic() {
        let (state, path) = test_state();
        let success: IpcResult<&str> =
            block_on(with_safe_handler_async("async_ok", &state, || async {
                Ok("done")
            }));
        assert_eq!(
            serde_json::to_string(&success).unwrap(),
            r#"{"ok":true,"data":"done"}"#
        );

        let panic_result: IpcResult<()> =
            block_on(with_safe_handler_async("async_panic", &state, || async {
                panic!("async boom");
            }));
        assert_eq!(
            serde_json::to_string(&panic_result).unwrap(),
            r#"{"ok":false,"error":{"code":"INTERNAL","message":"Internal error"}}"#
        );
        let log = read_log(&path);
        assert!(log.contains("async boom"));
        assert!(log.contains("\"stack\""));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
