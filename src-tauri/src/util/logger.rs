use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::Value;

pub const MAX_LOG_SIZE_BYTES: u64 = 5 * 1024 * 1024;
pub const MAX_LOG_FILES: usize = 3;
const BUNDLE_ID: &str = "com.systemdeck.app";
const LOG_FILE_NAME: &str = "systemdeck.log";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Trace,
    Debug,
    Info,
    Warn,
    Error,
}

impl LogLevel {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "trace" => Some(Self::Trace),
            "debug" => Some(Self::Debug),
            "info" => Some(Self::Info),
            "warn" => Some(Self::Warn),
            "error" => Some(Self::Error),
            _ => None,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Trace => "trace",
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }
}

#[derive(Debug)]
pub struct Logger {
    file: PathBuf,
    level: LogLevel,
    write_lock: Mutex<()>,
}

#[derive(Serialize)]
struct LogEntry<'a> {
    ts: String,
    level: &'a str,
    scope: &'a str,
    msg: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    meta: Option<Value>,
}

impl Logger {
    pub fn new(path: impl Into<PathBuf>, level: LogLevel) -> Self {
        Self {
            file: path.into(),
            level,
            write_lock: Mutex::new(()),
        }
    }

    pub fn level(&self) -> LogLevel {
        self.level
    }

    pub fn log(&self, level: LogLevel, scope: &str, msg: &str, meta: Option<&Value>) {
        if level < self.level {
            return;
        }
        let redacted_msg = redact_text(msg);
        let entry = LogEntry {
            ts: format_timestamp(SystemTime::now()),
            level: level.as_str(),
            scope,
            msg: &redacted_msg,
            meta: meta.map(redact),
        };
        let Ok(mut line) = serde_json::to_string(&entry) else {
            return;
        };
        line.push('\n');
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let _ = self.try_write_line(&line);
    }

    pub fn trace(&self, scope: &str, msg: &str, meta: Option<&Value>) {
        self.log(LogLevel::Trace, scope, msg, meta);
    }

    pub fn debug(&self, scope: &str, msg: &str, meta: Option<&Value>) {
        self.log(LogLevel::Debug, scope, msg, meta);
    }

    pub fn info(&self, scope: &str, msg: &str, meta: Option<&Value>) {
        self.log(LogLevel::Info, scope, msg, meta);
    }

    pub fn warn(&self, scope: &str, msg: &str, meta: Option<&Value>) {
        self.log(LogLevel::Warn, scope, msg, meta);
    }

    pub fn error(&self, scope: &str, msg: &str, meta: Option<&Value>) {
        self.log(LogLevel::Error, scope, msg, meta);
    }

    fn try_write_line(&self, line: &str) -> std::io::Result<()> {
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        rotate_if_needed(&self.file, line.len() as u64);
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)?;
        file.write_all(line.as_bytes())
    }
}

static GLOBAL_LOGGER: OnceLock<Arc<Logger>> = OnceLock::new();

pub fn global_logger() -> Arc<Logger> {
    GLOBAL_LOGGER
        .get_or_init(|| Arc::new(Logger::new(log_file_path(), resolve_log_level_from_env())))
        .clone()
}

pub fn log_dir() -> PathBuf {
    log_dir_from(std::env::var_os("LOCALAPPDATA").as_deref())
}

fn log_dir_from(local_app_data: Option<&OsStr>) -> PathBuf {
    match local_app_data {
        Some(value) if !value.is_empty() => PathBuf::from(value).join(BUNDLE_ID).join("logs"),
        _ => std::env::temp_dir().join("systemdeck").join("logs"),
    }
}

pub fn log_file_path() -> PathBuf {
    log_dir().join(LOG_FILE_NAME)
}

pub fn resolve_log_level(
    cli_arg: Option<&str>,
    env_system: Option<&str>,
    env_log: Option<&str>,
    default: LogLevel,
) -> LogLevel {
    cli_arg
        .and_then(LogLevel::parse)
        .or_else(|| env_system.and_then(LogLevel::parse))
        .or_else(|| env_log.and_then(LogLevel::parse))
        .unwrap_or(default)
}

pub fn resolve_log_level_from_env() -> LogLevel {
    let cli_arg =
        std::env::args().find_map(|arg| arg.strip_prefix("--log-level=").map(str::to_owned));
    let env_system = std::env::var("SYSTEMDECK_LOG_LEVEL").ok();
    let env_log = std::env::var("LOG_LEVEL").ok();
    let default = if cfg!(debug_assertions) {
        LogLevel::Debug
    } else {
        LogLevel::Info
    };
    resolve_log_level(
        cli_arg.as_deref(),
        env_system.as_deref(),
        env_log.as_deref(),
        default,
    )
}

fn backup_path(file: &Path, index: usize) -> PathBuf {
    let mut name = file.as_os_str().to_os_string();
    name.push(format!(".{index}"));
    PathBuf::from(name)
}

fn rotate_if_needed(file: &Path, next_entry_size: u64) {
    let current_size = fs::metadata(file).map(|meta| meta.len()).unwrap_or(0);
    if current_size + next_entry_size <= MAX_LOG_SIZE_BYTES {
        return;
    }
    let oldest = backup_path(file, MAX_LOG_FILES);
    if oldest.exists() {
        let _ = fs::remove_file(&oldest);
    }
    for index in (1..MAX_LOG_FILES).rev() {
        let source = backup_path(file, index);
        let destination = backup_path(file, index + 1);
        if source.exists() {
            let _ = fs::rename(&source, &destination);
        }
    }
    if file.exists() {
        let _ = fs::rename(file, backup_path(file, 1));
    }
}

pub fn redact(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(redact).collect()),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (key, item) in map {
                let value = if is_sensitive_key(key) {
                    Value::String("[REDACTED]".to_owned())
                } else {
                    redact(item)
                };
                out.insert(key.clone(), value);
            }
            Value::Object(out)
        }
        Value::String(text) => Value::String(redact_text(text)),
        other => other.clone(),
    }
}

fn is_sensitive_key(key: &str) -> bool {
    let lower = key.to_ascii_lowercase();
    if ["password", "token", "secret", "credential"]
        .iter()
        .any(|word| lower.contains(word))
    {
        return true;
    }
    if lower.contains("auth") && !lower.contains("author") {
        return true;
    }
    contains_key_token(key)
}

fn contains_key_token(key: &str) -> bool {
    let mut current = String::new();
    let mut previous_lowercase = false;
    for ch in key.chars() {
        if ch == '_' || ch == '-' {
            if current.eq_ignore_ascii_case("key") {
                return true;
            }
            current.clear();
            previous_lowercase = false;
            continue;
        }
        if ch.is_uppercase() && previous_lowercase && !current.is_empty() {
            if current.eq_ignore_ascii_case("key") {
                return true;
            }
            current.clear();
        }
        current.push(ch);
        previous_lowercase = ch.is_lowercase();
    }
    current.eq_ignore_ascii_case("key")
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

fn skip_ascii_whitespace(bytes: &[u8], mut index: usize) -> usize {
    while index < bytes.len() && bytes[index].is_ascii_whitespace() {
        index += 1;
    }
    index
}

fn find_quoted_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 2,
            b'"' => return Some(index + 1),
            _ => index += 1,
        }
    }
    None
}

fn push_replacement(out: &mut String, prefix: &str, suffix: &str) {
    out.push_str(prefix);
    out.push_str("[REDACTED]");
    out.push_str(suffix);
}

fn redact_quoted_pair(text: &str, start: usize, end: usize) -> Option<(usize, String)> {
    let bytes = text.as_bytes();
    let key = &text[start + 1..end - 1];
    if !is_sensitive_key(key) {
        return None;
    }
    let colon = skip_ascii_whitespace(bytes, end);
    if bytes.get(colon) != Some(&b':') {
        return None;
    }
    let value_start = skip_ascii_whitespace(bytes, colon + 1);
    if value_start >= bytes.len() {
        return None;
    }
    let mut out = String::new();
    if bytes[value_start] == b'"' {
        let value_end = find_quoted_end(bytes, value_start)?;
        out.push_str(&text[start..value_start + 1]);
        push_replacement(&mut out, "", "\"");
        Some((value_end, out))
    } else {
        let mut value_end = value_start;
        while value_end < bytes.len()
            && !matches!(
                bytes[value_end],
                b',' | b'}' | b']' | b'\n' | b'\r' | b' ' | b'\t'
            )
        {
            value_end += 1;
        }
        if value_end == value_start {
            return None;
        }
        out.push_str(&text[start..value_start]);
        push_replacement(&mut out, "", "");
        Some((value_end, out))
    }
}

fn redact_bare_pair(text: &str, start: usize, end: usize) -> Option<(usize, String)> {
    let bytes = text.as_bytes();
    let token = &text[start..end];
    if !is_sensitive_key(token) {
        return None;
    }
    let separator = skip_ascii_whitespace(bytes, end);
    if !matches!(bytes.get(separator), Some(b'=') | Some(b':')) {
        return None;
    }
    let value_start = skip_ascii_whitespace(bytes, separator + 1);
    if value_start >= bytes.len() {
        return None;
    }
    let mut out = String::new();
    if bytes[value_start] == b'"' {
        let value_end = find_quoted_end(bytes, value_start)?;
        out.push_str(&text[start..value_start + 1]);
        push_replacement(&mut out, "", "\"");
        Some((value_end, out))
    } else {
        let mut value_end = value_start;
        while value_end < bytes.len()
            && !matches!(
                bytes[value_end],
                b' ' | b'\t' | b'\n' | b'\r' | b',' | b';' | b'}' | b']' | b'&' | b')'
            )
        {
            value_end += 1;
        }
        if value_end == value_start {
            return None;
        }
        out.push_str(&text[start..value_start]);
        push_replacement(&mut out, "", "");
        Some((value_end, out))
    }
}

/// Redacts key-value pairs inside free-form strings (`"password":"x"`,
/// `token=...`) so renderer messages and stacks cannot bypass Log Redaction.
pub fn redact_text(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        if byte == b'"'
            && let Some(end) = find_quoted_end(bytes, index)
        {
            if let Some((next, replacement)) = redact_quoted_pair(text, index, end) {
                out.push_str(&replacement);
                index = next;
            } else {
                out.push_str(&text[index..end]);
                index = end;
            }
            continue;
        }
        if is_word_byte(byte) && (index == 0 || !is_word_byte(bytes[index - 1])) {
            let mut end = index;
            while end < bytes.len() && is_word_byte(bytes[end]) {
                end += 1;
            }
            if let Some((next, replacement)) = redact_bare_pair(text, index, end) {
                out.push_str(&replacement);
                index = next;
                continue;
            }
            out.push_str(&text[index..end]);
            index = end;
            continue;
        }
        let Some(ch) = text[index..].chars().next() else {
            break;
        };
        out.push(ch);
        index += ch.len_utf8();
    }
    out
}

pub fn format_timestamp(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = duration.as_secs() as i64;
    let millis = duration.subsec_millis();
    let days = seconds.div_euclid(86_400);
    let seconds_of_day = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let hour = seconds_of_day / 3_600;
    let minute = (seconds_of_day % 3_600) / 60;
    let second = seconds_of_day % 60;
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let day_of_era = (z - era * 146_097) as u64;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 {
        month_prime + 3
    } else {
        month_prime - 9
    } as u32;
    let year = if month <= 2 { year + 1 } else { year };
    (year, month, day)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::time::Duration;

    fn temp_log_path() -> PathBuf {
        test_support::temp_log_path("log-test")
    }

    fn read_last_entry(path: &Path) -> Value {
        let content = fs::read_to_string(path).unwrap();
        serde_json::from_str(content.lines().last().unwrap()).unwrap()
    }

    #[test]
    fn writes_json_lines_with_expected_fields() {
        let path = temp_log_path();
        let logger = Logger::new(&path, LogLevel::Debug);
        logger.info(
            "test-scope",
            "hello world",
            Some(&serde_json::json!({ "foo": "bar" })),
        );

        let entry = read_last_entry(&path);
        assert_eq!(entry["level"], "info");
        assert_eq!(entry["scope"], "test-scope");
        assert_eq!(entry["msg"], "hello world");
        assert_eq!(entry["meta"], serde_json::json!({ "foo": "bar" }));
        assert!(entry["ts"].as_str().unwrap().ends_with('Z'));

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn omits_meta_when_absent_and_filters_by_level() {
        let path = temp_log_path();
        let logger = Logger::new(&path, LogLevel::Info);
        logger.debug("main", "hidden", None);
        logger.info("main", "visible", None);

        let content = fs::read_to_string(&path).unwrap();
        assert!(!content.contains("hidden"));
        let entry = read_last_entry(&path);
        assert_eq!(entry["msg"], "visible");
        assert!(entry.get("meta").is_none());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn redacts_sensitive_keys_recursively() {
        let redacted = redact(&serde_json::json!({
            "username": "alice",
            "password": "secret123",
            "nested": { "token": "abc", "safe": "ok" },
            "mySecretKey": "hidden",
            "list": [{ "credential": "x", "ok": 1 }],
            "author": "bob",
            "auth": "bearer"
        }));
        assert_eq!(redacted["password"], "[REDACTED]");
        assert_eq!(redacted["nested"]["token"], "[REDACTED]");
        assert_eq!(redacted["nested"]["safe"], "ok");
        assert_eq!(redacted["mySecretKey"], "[REDACTED]");
        assert_eq!(redacted["list"][0]["credential"], "[REDACTED]");
        assert_eq!(redacted["list"][0]["ok"], 1);
        assert_eq!(redacted["username"], "alice");
        assert_eq!(redacted["author"], "bob");
        assert_eq!(redacted["auth"], "[REDACTED]");
        assert!(!is_sensitive_key("monkey"));
    }

    #[test]
    fn redacts_log_meta_before_writing() {
        let path = temp_log_path();
        let logger = Logger::new(&path, LogLevel::Debug);
        logger.warn(
            "ipc",
            "sensitive",
            Some(&serde_json::json!({ "authToken": "abc", "username": "alice" })),
        );

        let entry = read_last_entry(&path);
        assert_eq!(entry["meta"]["authToken"], "[REDACTED]");
        assert_eq!(entry["meta"]["username"], "alice");

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn redacts_sensitive_pairs_in_messages_and_meta_strings() {
        let path = temp_log_path();
        let logger = Logger::new(&path, LogLevel::Debug);
        logger.error(
            "renderer",
            "boom token=abc author=bob",
            Some(&serde_json::json!({
                "stack": r#"{"password":"visible-text","safe":"ok"}"#,
            })),
        );

        let entry = read_last_entry(&path);
        assert_eq!(entry["msg"], "boom token=[REDACTED] author=bob");
        assert_eq!(
            entry["meta"]["stack"],
            r#"{"password":"[REDACTED]","safe":"ok"}"#
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn redacts_only_key_value_pairs_in_text() {
        assert_eq!(
            redact_text(r#"{"password":"visible-text"}"#),
            r#"{"password":"[REDACTED]"}"#
        );
        assert_eq!(
            redact_text("token=abc&user=alice"),
            "token=[REDACTED]&user=alice"
        );
        assert_eq!(redact_text("password: hunter2"), "password: [REDACTED]");
        assert_eq!(
            redact_text("author=alice monkey=1"),
            "author=alice monkey=1"
        );
        assert_eq!(redact_text("plain text"), "plain text");
    }

    #[test]
    fn resolves_log_level_with_expected_precedence() {
        assert_eq!(
            resolve_log_level(None, None, None, LogLevel::Debug),
            LogLevel::Debug
        );
        assert_eq!(
            resolve_log_level(None, None, Some("warn"), LogLevel::Debug),
            LogLevel::Warn
        );
        assert_eq!(
            resolve_log_level(None, Some("error"), Some("warn"), LogLevel::Debug),
            LogLevel::Error
        );
        assert_eq!(
            resolve_log_level(Some("trace"), Some("error"), Some("warn"), LogLevel::Debug),
            LogLevel::Trace
        );
        assert_eq!(LogLevel::parse(" INFO "), Some(LogLevel::Info));
        assert_eq!(LogLevel::parse("nope"), None);
    }

    #[test]
    fn formats_iso_utc_timestamp() {
        assert_eq!(format_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");
        assert_eq!(
            format_timestamp(UNIX_EPOCH + Duration::from_secs(1_700_000_000)),
            "2023-11-14T22:13:20.000Z"
        );
        assert_eq!(
            format_timestamp(UNIX_EPOCH + Duration::from_millis(1_700_000_000_123)),
            "2023-11-14T22:13:20.123Z"
        );
    }

    #[test]
    fn uses_canonical_log_dir_and_temp_fallback() {
        let local = log_dir_from(Some(OsStr::new(r"C:\Users\alice\AppData\Local")));
        assert!(local.ends_with(Path::new("com.systemdeck.app").join("logs")));
        let fallback = log_dir_from(None);
        assert!(fallback.ends_with(Path::new("systemdeck").join("logs")));
    }

    #[test]
    fn rotates_when_exceeding_max_size() {
        let path = temp_log_path();
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let near_limit = (MAX_LOG_SIZE_BYTES as usize) - 50;
        fs::write(&path, "a".repeat(near_limit)).unwrap();
        let logger = Logger::new(&path, LogLevel::Debug);

        logger.info(
            "main",
            "trigger rotation",
            Some(&serde_json::json!({ "x": "1".repeat(200) })),
        );

        assert!(backup_path(&path, 1).exists());
        let rotated = fs::read_to_string(backup_path(&path, 1)).unwrap();
        assert!(rotated.starts_with("aaaaaaaaaa"));
        let current = fs::read_to_string(&path).unwrap();
        assert!(current.contains("trigger rotation"));

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn does_not_panic_when_log_path_is_invalid() {
        let path = std::env::temp_dir().join("systemdeck-log-test-invalid\0bad.log");
        let logger = Logger::new(&path, LogLevel::Debug);
        logger.info("main", "no crash", None);
    }
}
