use std::cmp::Ordering;

use serde::{Deserialize, Serialize};

use crate::system::process_protection::classify_protected_process_name;
use crate::util::math::{non_empty, round_to_tenth};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessEntry {
    pub pid: u32,
    pub name: String,
    pub cpu_percent: Option<f64>,
    pub working_set_bytes: u64,
    pub exec_path: Option<String>,
    pub protected: bool,
    pub command_line: Option<String>,
    pub thread_count: u32,
    pub creation_time: Option<i64>,
    pub parent_pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ProcessSnapshot {
    pub timestamp: u64,
    pub processes: Vec<ProcessEntry>,
}

/// Raw WMI `Win32_Process` row; mirrors the fields selected in `process_monitor`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "PascalCase")]
pub struct ProcessRow {
    pub process_id: Option<u32>,
    pub name: Option<String>,
    pub executable_path: Option<String>,
    pub working_set_size: Option<u64>,
    pub user_mode_time: Option<u64>,
    pub kernel_mode_time: Option<u64>,
    pub command_line: Option<String>,
    pub thread_count: Option<u32>,
    pub creation_date: Option<String>,
    pub parent_process_id: Option<u32>,
}

/// Parses CIM datetime (`YYYYMMDDHHMMSS.mmmmmm±UUU`, offset in minutes) to
/// epoch-ms, mirroring Electron's `parseCimDateTime` (Unavailable on bad input).
pub fn parse_cim_datetime(value: Option<&str>) -> Option<i64> {
    let bytes = value?.as_bytes();
    if bytes.len() < 19 || !bytes[..14].iter().all(u8::is_ascii_digit) || bytes[14] != b'.' {
        return None;
    }
    let mut sign_index = 15;
    while sign_index < bytes.len() && bytes[sign_index].is_ascii_digit() {
        sign_index += 1;
    }
    if sign_index == 15 || sign_index + 4 != bytes.len() {
        return None;
    }
    let sign = bytes[sign_index];
    if sign != b'+' && sign != b'-' {
        return None;
    }
    let offset_bytes = &bytes[sign_index + 1..];
    if !offset_bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let year = parse_digits(&bytes[0..4])?;
    let month = parse_digits(&bytes[4..6])?;
    let day = parse_digits(&bytes[6..8])?;
    let hour = parse_digits(&bytes[8..10])?;
    let minute = parse_digits(&bytes[10..12])?;
    let second = parse_digits(&bytes[12..14])?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return None;
    }
    let offset_minutes = parse_digits(offset_bytes)?;
    let days = days_from_civil(year, month, day);
    let utc_ms = (days * 86_400 + hour * 3_600 + minute * 60 + second) * 1_000;
    let offset_ms = offset_minutes * 60_000;
    Some(if sign == b'+' {
        utc_ms - offset_ms
    } else {
        utc_ms + offset_ms
    })
}

fn parse_digits(bytes: &[u8]) -> Option<i64> {
    let mut value = 0i64;
    for byte in bytes {
        value = value.checked_mul(10)?.checked_add(i64::from(byte - b'0'))?;
    }
    Some(value)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let month_prime = if month > 2 { month - 3 } else { month + 9 };
    let doy = (153 * month_prime + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn to_process_entry(row: &ProcessRow, cpu_percent: Option<f64>) -> ProcessEntry {
    ProcessEntry {
        pid: row.process_id.unwrap_or(0),
        name: row.name.clone().unwrap_or_else(|| "unknown".to_owned()),
        cpu_percent,
        working_set_bytes: row.working_set_size.unwrap_or(0),
        exec_path: non_empty(row.executable_path.as_deref()),
        protected: classify_protected_process_name(row.name.as_deref()),
        command_line: non_empty(row.command_line.as_deref()),
        thread_count: row.thread_count.unwrap_or(0),
        creation_time: parse_cim_datetime(row.creation_date.as_deref()),
        parent_pid: row.parent_process_id,
    }
}

fn same_process(prev: &ProcessRow, cur: &ProcessRow) -> bool {
    match (
        parse_cim_datetime(prev.creation_date.as_deref()),
        parse_cim_datetime(cur.creation_date.as_deref()),
    ) {
        (Some(prev_created), Some(cur_created)) => prev_created == cur_created,
        _ => false,
    }
}

fn process_time(row: &ProcessRow) -> Option<u64> {
    row.user_mode_time?.checked_add(row.kernel_mode_time?)
}

/// #71: share of total compute power (0–100%) — delta divided by elapsed window,
/// 100 ns units and logical core count. Unavailable/regressed/new-PID cases yield
/// `None` instead of invented numbers; Renderer clipping is intentionally absent.
pub fn cpu_percent_delta(
    prev: &ProcessRow,
    cur: &ProcessRow,
    elapsed_ms: i64,
    logical_cores: u32,
) -> Option<f64> {
    if elapsed_ms <= 0 || logical_cores == 0 || !same_process(prev, cur) {
        return None;
    }
    let prev_total = process_time(prev)?;
    let cur_total = process_time(cur)?;
    let delta = cur_total.checked_sub(prev_total)?;
    let denominator = (elapsed_ms as f64) * 10_000.0 * f64::from(logical_cores);
    if !denominator.is_finite() || denominator <= 0.0 {
        return None;
    }
    let value = 100.0 * (delta as f64) / denominator;
    if !value.is_finite() {
        return None;
    }
    Some(round_to_tenth(value))
}

/// Parity with Shared `compareProcessEntryByCpuPid`: cpuPercent desc with null
/// last, then pid asc.
pub fn compare_process_entries(a: &ProcessEntry, b: &ProcessEntry) -> Ordering {
    match (a.cpu_percent, b.cpu_percent) {
        (Some(left), Some(right)) => right.total_cmp(&left).then_with(|| a.pid.cmp(&b.pid)),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => a.pid.cmp(&b.pid),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base_row() -> ProcessRow {
        ProcessRow {
            process_id: Some(4242),
            name: Some("chrome.exe".to_owned()),
            executable_path: Some(
                "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".to_owned(),
            ),
            working_set_size: Some(1_048_576),
            user_mode_time: Some(100),
            kernel_mode_time: Some(50),
            command_line: Some("chrome.exe --type=renderer".to_owned()),
            thread_count: Some(7),
            creation_date: Some("20250101123456.000000+060".to_owned()),
            parent_process_id: Some(1000),
        }
    }

    fn timed_row(pid: u32, user: Option<u64>, kernel: Option<u64>) -> ProcessRow {
        ProcessRow {
            process_id: Some(pid),
            name: Some(format!("p{pid}.exe")),
            user_mode_time: user,
            kernel_mode_time: kernel,
            creation_date: Some("20250101123456.000000+060".to_owned()),
            ..ProcessRow::default()
        }
    }

    #[test]
    fn maps_all_process_fields() {
        let entry = to_process_entry(&base_row(), Some(12.5));
        assert_eq!(
            entry,
            ProcessEntry {
                pid: 4242,
                name: "chrome.exe".to_owned(),
                cpu_percent: Some(12.5),
                working_set_bytes: 1_048_576,
                exec_path: Some(
                    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".to_owned()
                ),
                protected: false,
                command_line: Some("chrome.exe --type=renderer".to_owned()),
                thread_count: 7,
                creation_time: Some(1_735_731_296_000),
                parent_pid: Some(1000),
            }
        );
    }

    #[test]
    fn maps_fallbacks_and_protected_flag_like_electron() {
        let entry = to_process_entry(&ProcessRow::default(), None);
        assert_eq!(entry.pid, 0);
        assert_eq!(entry.name, "unknown");
        assert_eq!(entry.cpu_percent, None);
        assert_eq!(entry.working_set_bytes, 0);
        assert_eq!(entry.exec_path, None);
        assert!(!entry.protected);
        assert_eq!(entry.command_line, None);
        assert_eq!(entry.thread_count, 0);
        assert_eq!(entry.creation_time, None);
        assert_eq!(entry.parent_pid, None);

        let blank = ProcessRow {
            executable_path: Some("   ".to_owned()),
            command_line: Some(String::new()),
            ..ProcessRow::default()
        };
        let blank_entry = to_process_entry(&blank, Some(0.0));
        assert_eq!(blank_entry.exec_path, None);
        assert_eq!(blank_entry.command_line, None);

        let protected = ProcessRow {
            name: Some("lsass.exe".to_owned()),
            ..ProcessRow::default()
        };
        assert!(to_process_entry(&protected, Some(0.0)).protected);
    }

    #[test]
    fn parses_cim_datetime_with_positive_and_negative_offsets() {
        assert_eq!(
            parse_cim_datetime(Some("20250101123456.123456+060")),
            Some(1_735_731_296_000)
        );
        assert_eq!(
            parse_cim_datetime(Some("20250101123456.000000-300")),
            Some(1_735_752_896_000)
        );
        assert_eq!(parse_cim_datetime(None), None);
        assert_eq!(parse_cim_datetime(Some("")), None);
        assert_eq!(parse_cim_datetime(Some("not-a-date")), None);
        assert_eq!(parse_cim_datetime(Some("20251301123456.000000+000")), None);
        assert_eq!(parse_cim_datetime(Some("20250100123456.000000+000")), None);
        assert_eq!(parse_cim_datetime(Some("20250101123456.000000+00")), None);
    }

    #[test]
    fn normalizes_cpu_percent_for_one_four_eight_and_sixteen_logical_cores() {
        for cores in [1u32, 4, 8, 16] {
            let elapsed_ms = 5_000i64;
            let full_load_ticks = elapsed_ms as u64 * 10_000 * u64::from(cores);
            let prev = timed_row(1, Some(0), Some(0));
            let cur = timed_row(1, Some(full_load_ticks), Some(0));
            assert_eq!(
                cpu_percent_delta(&prev, &cur, elapsed_ms, cores),
                Some(100.0),
                "cores={cores}"
            );
        }

        let prev = timed_row(1, Some(0), Some(0));
        let cur = timed_row(1, Some(5_000 * 10_000), Some(0));
        assert_eq!(cpu_percent_delta(&prev, &cur, 5_000, 8), Some(12.5));
        assert_eq!(cpu_percent_delta(&prev, &cur, 5_000, 16), Some(6.3));
    }

    #[test]
    fn returns_unavailable_for_regression_missing_counters_and_bad_window() {
        let prev = timed_row(1, Some(500), Some(100));
        let regression = timed_row(1, Some(100), Some(100));
        assert_eq!(cpu_percent_delta(&prev, &regression, 5_000, 8), None);

        let missing_prev = timed_row(1, None, Some(100));
        let cur = timed_row(1, Some(600), Some(100));
        assert_eq!(cpu_percent_delta(&missing_prev, &cur, 5_000, 8), None);

        let prev = timed_row(1, Some(500), Some(100));
        let missing_cur = timed_row(1, Some(600), None);
        assert_eq!(cpu_percent_delta(&prev, &missing_cur, 5_000, 8), None);

        assert_eq!(cpu_percent_delta(&prev, &cur, 0, 8), None);
        assert_eq!(cpu_percent_delta(&prev, &cur, -100, 8), None);
        assert_eq!(cpu_percent_delta(&prev, &cur, 5_000, 0), None);
    }

    #[test]
    fn rejects_pid_reuse_with_different_or_missing_creation_date() {
        let prev = timed_row(1, Some(100), Some(100));
        let mut reused = timed_row(1, Some(600), Some(100));
        reused.creation_date = Some("20250101123457.000000+060".to_owned());
        assert_eq!(cpu_percent_delta(&prev, &reused, 5_000, 8), None);

        let mut missing_prev = prev.clone();
        missing_prev.creation_date = None;
        assert_eq!(cpu_percent_delta(&missing_prev, &reused, 5_000, 8), None);

        let mut missing_cur = timed_row(1, Some(600), Some(100));
        missing_cur.creation_date = None;
        assert_eq!(cpu_percent_delta(&prev, &missing_cur, 5_000, 8), None);
    }

    #[test]
    fn sorts_by_cpu_desc_with_nulls_last_then_pid_asc() {
        let mut entries = [
            to_process_entry(&timed_row(4, Some(0), Some(0)), None),
            to_process_entry(&timed_row(2, Some(0), Some(0)), Some(50.0)),
            to_process_entry(&timed_row(3, Some(0), Some(0)), Some(10.0)),
            to_process_entry(&timed_row(1, Some(0), Some(0)), Some(50.0)),
            to_process_entry(&timed_row(5, Some(0), Some(0)), None),
        ];
        entries.sort_by(compare_process_entries);
        assert_eq!(
            entries.iter().map(|entry| entry.pid).collect::<Vec<_>>(),
            vec![1, 2, 3, 4, 5]
        );
    }

    #[test]
    fn process_snapshot_mirrors_shared_contract_json() {
        let snapshot = ProcessSnapshot {
            timestamp: 1_700_000_000_000,
            processes: vec![
                ProcessEntry {
                    pid: 4242,
                    name: "chrome.exe".to_owned(),
                    cpu_percent: Some(12.5),
                    working_set_bytes: 1_048_576,
                    exec_path: Some(
                        "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe".to_owned(),
                    ),
                    protected: false,
                    command_line: Some("chrome.exe --type=renderer".to_owned()),
                    thread_count: 7,
                    creation_time: Some(1_735_731_296_000),
                    parent_pid: Some(1000),
                },
                ProcessEntry {
                    pid: 7,
                    name: "unknown".to_owned(),
                    cpu_percent: None,
                    working_set_bytes: 0,
                    exec_path: None,
                    protected: true,
                    command_line: None,
                    thread_count: 0,
                    creation_time: None,
                    parent_pid: None,
                },
            ],
        };
        assert_eq!(
            serde_json::to_string(&snapshot).unwrap(),
            r#"{"timestamp":1700000000000,"processes":[{"pid":4242,"name":"chrome.exe","cpuPercent":12.5,"workingSetBytes":1048576,"execPath":"C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe","protected":false,"commandLine":"chrome.exe --type=renderer","threadCount":7,"creationTime":1735731296000,"parentPid":1000},{"pid":7,"name":"unknown","cpuPercent":null,"workingSetBytes":0,"execPath":null,"protected":true,"commandLine":null,"threadCount":0,"creationTime":null,"parentPid":null}]}"#
        );
    }
}
