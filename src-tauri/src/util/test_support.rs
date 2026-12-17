use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::util::logger::{LogLevel, Logger};

static COUNTER: AtomicUsize = AtomicUsize::new(0);

pub fn temp_dir(prefix: &str) -> PathBuf {
    let id = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("systemdeck-{prefix}-{}-{id}", std::process::id()))
}

pub fn temp_log_path(prefix: &str) -> PathBuf {
    temp_dir(prefix).join("systemdeck.log")
}

pub fn temp_logger(prefix: &str) -> (Arc<Logger>, PathBuf) {
    let path = temp_log_path(prefix);
    let logger = Arc::new(Logger::new(&path, LogLevel::Debug));
    (logger, path)
}
