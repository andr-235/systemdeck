use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use windows::Win32::System::SystemInformation::{
    ComputerNameDnsHostname, GetComputerNameExW, GetTickCount64,
};
use windows::core::PWSTR;
use wmi::WMIConnection;

use crate::monitoring::cache::CachedSource;
use crate::util::logger::Logger;

pub const WMI_TIMEOUT: Duration = Duration::from_secs(5);
const COMPUTER_NAME_BUFFER_LEN: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SystemInfoResponse {
    pub os_name: String,
    pub os_version: String,
    pub os_build: String,
    pub hostname: String,
    pub uptime_seconds: u64,
    pub arch: String,
    pub manufacturer: Option<String>,
    pub system_model: Option<String>,
    pub motherboard_manufacturer: Option<String>,
    pub motherboard_product: Option<String>,
    pub installed_ram_bytes: Option<u64>,
}

pub trait SystemInfoSource: Send + Sync {
    fn fetch(&self) -> Result<SystemInfoResponse, String>;
}

pub struct SystemInfoMonitor {
    source: Arc<dyn SystemInfoSource>,
    cache: CachedSource<SystemInfoResponse>,
}

impl SystemInfoMonitor {
    pub fn new(source: Arc<dyn SystemInfoSource>) -> Self {
        Self {
            source,
            cache: CachedSource::new(),
        }
    }

    pub fn get_info(&self) -> Result<SystemInfoResponse, String> {
        self.cache.get_or_fetch(|| self.source.fetch())
    }
}

type WmiJob = mpsc::Sender<Result<SystemInfoResponse, String>>;

struct WmiWorker {
    sender: Mutex<Option<mpsc::Sender<WmiJob>>>,
}

impl WmiWorker {
    fn new() -> Self {
        Self {
            sender: Mutex::new(None),
        }
    }

    fn sender(&self) -> Result<mpsc::Sender<WmiJob>, String> {
        let mut sender = self
            .sender
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(existing) = sender.as_ref() {
            return Ok(existing.clone());
        }
        let (job_sender, job_receiver) = mpsc::channel::<WmiJob>();
        std::thread::Builder::new()
            .name("wmi-worker".to_owned())
            .spawn(move || wmi_worker_loop(job_receiver))
            .map_err(|error| format!("spawn WMI worker: {error}"))?;
        *sender = Some(job_sender.clone());
        Ok(job_sender)
    }
}

fn wmi_worker_loop(receiver: mpsc::Receiver<WmiJob>) {
    // WMIConnection stays on this thread; a hung COM call blocks only this worker.
    let mut connection: Option<Result<WMIConnection, String>> = None;
    while let Ok(reply) = receiver.recv() {
        let result = match connection.get_or_insert_with(|| {
            WMIConnection::new().map_err(|error| format!("WMI connection failed: {error}"))
        }) {
            Ok(connection) => fetch_windows_system_info(connection),
            Err(error) => Err(error.clone()),
        };
        let _ = reply.send(result);
    }
}

pub struct WindowsSystemInfoSource {
    worker: WmiWorker,
    logger: Arc<Logger>,
}

impl WindowsSystemInfoSource {
    pub fn new(logger: Arc<Logger>) -> Self {
        Self {
            worker: WmiWorker::new(),
            logger,
        }
    }
}

impl SystemInfoSource for WindowsSystemInfoSource {
    fn fetch(&self) -> Result<SystemInfoResponse, String> {
        let sender = self.worker.sender()?;
        let (reply_sender, reply_receiver) = mpsc::channel();
        sender
            .send(reply_sender)
            .map_err(|_| "WMI worker unavailable".to_owned())?;
        wait_for_wmi_reply(reply_receiver, WMI_TIMEOUT, &self.logger)
    }
}

fn wait_for_wmi_reply(
    receiver: mpsc::Receiver<Result<SystemInfoResponse, String>>,
    timeout: Duration,
    logger: &Logger,
) -> Result<SystemInfoResponse, String> {
    match receiver.recv_timeout(timeout) {
        Ok(result) => result,
        Err(mpsc::RecvTimeoutError::Timeout) => {
            logger.error(
                "wmi",
                "WMI system info timed out",
                Some(&serde_json::json!({ "timeoutMs": timeout.as_millis() as u64 })),
            );
            Ok(unavailable_system_info())
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err("WMI worker disconnected".to_owned()),
    }
}

fn unavailable_system_info() -> SystemInfoResponse {
    build_system_info(
        None,
        None,
        None,
        read_hostname().unwrap_or_default(),
        unsafe { GetTickCount64() } / 1000,
        map_arch(std::env::consts::ARCH),
    )
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct OperatingSystemRow {
    caption: Option<String>,
    version: Option<String>,
    build_number: Option<String>,
    total_visible_memory_size: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct ComputerSystemRow {
    manufacturer: Option<String>,
    model: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct BaseBoardRow {
    manufacturer: Option<String>,
    product: Option<String>,
}

fn fetch_windows_system_info(connection: &WMIConnection) -> Result<SystemInfoResponse, String> {
    let os_rows: Vec<OperatingSystemRow> = connection
        .raw_query(
            "SELECT Caption, Version, BuildNumber, TotalVisibleMemorySize \
             FROM Win32_OperatingSystem",
        )
        .map_err(|error| format!("WMI Win32_OperatingSystem failed: {error}"))?;
    let computer_rows: Vec<ComputerSystemRow> = connection
        .raw_query("SELECT Manufacturer, Model FROM Win32_ComputerSystem")
        .map_err(|error| format!("WMI Win32_ComputerSystem failed: {error}"))?;
    let board_rows: Vec<BaseBoardRow> = connection
        .raw_query("SELECT Manufacturer, Product FROM Win32_BaseBoard")
        .map_err(|error| format!("WMI Win32_BaseBoard failed: {error}"))?;
    let hostname = read_hostname()?;
    let uptime_seconds = unsafe { GetTickCount64() } / 1000;
    Ok(build_system_info(
        os_rows.first(),
        computer_rows.first(),
        board_rows.first(),
        hostname,
        uptime_seconds,
        map_arch(std::env::consts::ARCH),
    ))
}

fn build_system_info(
    os: Option<&OperatingSystemRow>,
    computer: Option<&ComputerSystemRow>,
    board: Option<&BaseBoardRow>,
    hostname: String,
    uptime_seconds: u64,
    arch: String,
) -> SystemInfoResponse {
    let os_name = os
        .and_then(|row| non_empty_string(row.caption.as_deref()))
        .unwrap_or_else(|| "Windows".to_owned());
    let os_version = os
        .and_then(|row| non_empty_string(row.version.as_deref()))
        .unwrap_or_default();
    let os_build = os
        .and_then(|row| non_empty_string(row.build_number.as_deref()))
        .unwrap_or_default();
    let installed_ram_bytes = ram_bytes_from_kb(os.and_then(|row| row.total_visible_memory_size));
    SystemInfoResponse {
        os_name,
        os_version,
        os_build,
        hostname,
        uptime_seconds,
        arch,
        manufacturer: computer.and_then(|row| non_empty_string(row.manufacturer.as_deref())),
        system_model: computer.and_then(|row| non_empty_string(row.model.as_deref())),
        motherboard_manufacturer: board
            .and_then(|row| non_empty_string(row.manufacturer.as_deref())),
        motherboard_product: board.and_then(|row| non_empty_string(row.product.as_deref())),
        installed_ram_bytes,
    }
}

fn non_empty_string(value: Option<&str>) -> Option<String> {
    value
        .filter(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn ram_bytes_from_kb(kilobytes: Option<u64>) -> Option<u64> {
    kilobytes
        .filter(|value| *value > 0)
        .and_then(|value| value.checked_mul(1024))
}

fn read_hostname() -> Result<String, String> {
    let mut buffer = [0u16; COMPUTER_NAME_BUFFER_LEN];
    let mut size = buffer.len() as u32;
    unsafe {
        GetComputerNameExW(
            ComputerNameDnsHostname,
            Some(PWSTR(buffer.as_mut_ptr())),
            &mut size,
        )
    }
    .map_err(|error| format!("GetComputerNameExW failed: {error}"))?;
    let length = (size as usize).min(buffer.len());
    Ok(String::from_utf16_lossy(&buffer[..length]))
}

pub fn map_arch(arch: &str) -> String {
    match arch {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        "x86" => "ia32",
        other => other,
    }
    .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeSource {
        calls: AtomicUsize,
        fail_first: bool,
    }

    impl SystemInfoSource for FakeSource {
        fn fetch(&self) -> Result<SystemInfoResponse, String> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_first && call == 1 {
                return Err("WMI unavailable".to_owned());
            }
            Ok(sample_response())
        }
    }

    fn sample_response() -> SystemInfoResponse {
        SystemInfoResponse {
            os_name: "Windows 11 Pro".to_owned(),
            os_version: "10.0.22631".to_owned(),
            os_build: "22631".to_owned(),
            hostname: "DESKTOP-1".to_owned(),
            uptime_seconds: 1234,
            arch: "x64".to_owned(),
            manufacturer: Some("Contoso".to_owned()),
            system_model: Some("Model X".to_owned()),
            motherboard_manufacturer: None,
            motherboard_product: None,
            installed_ram_bytes: Some(16 * 1024 * 1024 * 1024),
        }
    }

    #[test]
    fn monitor_caches_first_successful_fetch() {
        let source = Arc::new(FakeSource {
            calls: AtomicUsize::new(0),
            fail_first: false,
        });
        let monitor = SystemInfoMonitor::new(source.clone());
        let first = monitor.get_info().unwrap();
        let second = monitor.get_info().unwrap();
        assert_eq!(first, sample_response());
        assert_eq!(second, first);
        assert_eq!(source.calls.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn monitor_does_not_cache_errors() {
        let source = Arc::new(FakeSource {
            calls: AtomicUsize::new(0),
            fail_first: true,
        });
        let monitor = SystemInfoMonitor::new(source.clone());
        assert_eq!(monitor.get_info().unwrap_err(), "WMI unavailable");
        assert_eq!(monitor.get_info().unwrap(), sample_response());
        assert_eq!(source.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn build_system_info_maps_rows_and_fallbacks() {
        let os = OperatingSystemRow {
            caption: Some("   ".to_owned()),
            version: None,
            build_number: Some(String::new()),
            total_visible_memory_size: Some(0),
        };
        let computer = ComputerSystemRow {
            manufacturer: Some(" ".to_owned()),
            model: Some("Model X".to_owned()),
        };
        let board = BaseBoardRow {
            manufacturer: Some("BoardCo".to_owned()),
            product: None,
        };
        let info = build_system_info(
            Some(&os),
            Some(&computer),
            Some(&board),
            "HOST".to_owned(),
            42,
            "x64".to_owned(),
        );
        assert_eq!(info.os_name, "Windows");
        assert_eq!(info.os_version, "");
        assert_eq!(info.os_build, "");
        assert_eq!(info.manufacturer, None);
        assert_eq!(info.system_model.as_deref(), Some("Model X"));
        assert_eq!(info.motherboard_manufacturer.as_deref(), Some("BoardCo"));
        assert_eq!(info.motherboard_product, None);
        assert_eq!(info.installed_ram_bytes, None);
    }

    #[test]
    fn build_system_info_converts_memory_kb_to_bytes() {
        let os = OperatingSystemRow {
            caption: Some("Windows 10".to_owned()),
            version: Some("10.0.19045".to_owned()),
            build_number: Some("19045".to_owned()),
            total_visible_memory_size: Some(16_000_000),
        };
        let info = build_system_info(
            Some(&os),
            None,
            None,
            "HOST".to_owned(),
            0,
            "x64".to_owned(),
        );
        assert_eq!(info.os_name, "Windows 10");
        assert_eq!(info.installed_ram_bytes, Some(16_384_000_000));
        assert_eq!(info.manufacturer, None);
    }

    #[test]
    fn maps_arch_to_node_process_arch_values() {
        assert_eq!(map_arch("x86_64"), "x64");
        assert_eq!(map_arch("aarch64"), "arm64");
        assert_eq!(map_arch("x86"), "ia32");
        assert_eq!(map_arch("riscv64"), "riscv64");
    }

    #[test]
    fn wmi_timeout_returns_unavailable_value_and_logs() {
        let (logger, path) = test_support::temp_logger("system-info-timeout-test");
        let (sender, receiver) = mpsc::channel();
        let info = wait_for_wmi_reply(receiver, Duration::from_millis(10), &logger).unwrap();
        assert_eq!(info.os_name, "Windows");
        assert_eq!(info.os_version, "");
        assert_eq!(info.manufacturer, None);
        let log = fs::read_to_string(&path).unwrap();
        assert!(log.contains("WMI system info timed out"));
        assert!(log.contains("timeoutMs"));
        drop(sender);
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn wmi_disconnect_returns_error() {
        let (logger, path) = test_support::temp_logger("system-info-disconnect-test");
        let (sender, receiver) = mpsc::channel();
        drop(sender);
        let error = wait_for_wmi_reply(receiver, Duration::from_millis(10), &logger).unwrap_err();
        assert!(error.contains("disconnected"));
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
