use std::mem::size_of;
use std::sync::Arc;

use serde::Serialize;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, REG_DWORD, REG_QWORD, REG_VALUE_TYPE, RRF_RT_REG_DWORD, RRF_RT_REG_QWORD,
    RRF_RT_REG_SZ, RegGetValueW,
};
use windows::Win32::System::SystemInformation::{
    GROUP_AFFINITY, GetLogicalProcessorInformationEx, GetSystemInfo, PROCESSOR_RELATIONSHIP,
    RelationProcessorCore, SYSTEM_INFO,
};
use windows::core::{PCWSTR, w};

use crate::monitoring::cache::CachedSource;

const HEADER_SIZE: usize = size_of::<u32>() + size_of::<u32>();

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfoResponse {
    pub model: String,
    pub clock_mhz: u64,
    pub logical_cores: u32,
    pub physical_cores: Option<u32>,
}

pub trait CpuInfoSource: Send + Sync {
    fn fetch(&self) -> Result<CpuInfoResponse, String>;
}

pub struct CpuInfoMonitor {
    source: Arc<dyn CpuInfoSource>,
    cache: CachedSource<CpuInfoResponse>,
}

impl CpuInfoMonitor {
    pub fn new(source: Arc<dyn CpuInfoSource>) -> Self {
        Self {
            source,
            cache: CachedSource::new(),
        }
    }

    pub fn get_info(&self) -> Result<CpuInfoResponse, String> {
        self.cache.get_or_fetch(|| self.source.fetch())
    }
}

pub struct WindowsCpuInfoSource;

impl CpuInfoSource for WindowsCpuInfoSource {
    fn fetch(&self) -> Result<CpuInfoResponse, String> {
        let model = read_registry_string(
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
        );
        let clock_mhz = read_registry_number(
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("~MHz"),
        );
        let (physical_cores, logical_cores) = read_core_counts();
        Ok(build_cpu_info(
            model,
            clock_mhz,
            physical_cores,
            logical_cores,
        ))
    }
}

fn build_cpu_info(
    model: Option<String>,
    clock_mhz: Option<u64>,
    physical_cores: Option<u32>,
    logical_cores: u32,
) -> CpuInfoResponse {
    CpuInfoResponse {
        model: model.unwrap_or_default(),
        clock_mhz: clock_mhz.unwrap_or(0),
        logical_cores,
        physical_cores,
    }
}

fn read_registry_string(subkey: PCWSTR, value: PCWSTR) -> Option<String> {
    let mut size: u32 = 0;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS || size < 2 {
        return None;
    }
    let mut buffer = vec![0u16; (size as usize).div_ceil(size_of::<u16>())];
    let mut data_size = size;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_SZ,
            None,
            Some(buffer.as_mut_ptr().cast()),
            Some(&mut data_size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..length]);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

fn read_registry_number(subkey: PCWSTR, value: PCWSTR) -> Option<u64> {
    let mut kind = REG_VALUE_TYPE(0);
    let mut data = [0u8; 8];
    let mut size = data.len() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            subkey,
            value,
            RRF_RT_REG_DWORD | RRF_RT_REG_QWORD,
            Some(&mut kind),
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    if kind == REG_DWORD && size >= 4 {
        Some(u64::from(u32::from_le_bytes([
            data[0], data[1], data[2], data[3],
        ])))
    } else if kind == REG_QWORD && size >= 8 {
        Some(u64::from_le_bytes(data))
    } else {
        None
    }
}

fn read_core_counts() -> (Option<u32>, u32) {
    match logical_processor_core_counts() {
        Some(counts) => (Some(counts.0), counts.1),
        None => (None, fallback_logical_cores()),
    }
}

fn logical_processor_core_counts() -> Option<(u32, u32)> {
    let mut length: u32 = 0;
    let _ = unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut length) };
    if length == 0 {
        return None;
    }
    let mut buffer = vec![0u64; (length as usize).div_ceil(size_of::<u64>())];
    let status = unsafe {
        GetLogicalProcessorInformationEx(
            RelationProcessorCore,
            Some(buffer.as_mut_ptr().cast()),
            &mut length,
        )
    };
    if status.is_err() {
        return None;
    }

    let bytes = buffer.as_ptr().cast::<u8>();
    let total = length as usize;
    let mut offset = 0usize;
    let mut physical = 0u32;
    let mut logical = 0u32;
    while offset + HEADER_SIZE <= total {
        // Buffer from Win32 is packed variable-length records; read fields unaligned.
        let relationship = unsafe { std::ptr::read_unaligned(bytes.add(offset).cast::<u32>()) };
        let size =
            unsafe { std::ptr::read_unaligned(bytes.add(offset + 4).cast::<u32>()) } as usize;
        if size < HEADER_SIZE || offset + size > total {
            break;
        }
        if relationship == RelationProcessorCore.0 as u32 {
            physical += 1;
            if size >= HEADER_SIZE + size_of::<PROCESSOR_RELATIONSHIP>() {
                let processor = unsafe {
                    std::ptr::read_unaligned(
                        bytes
                            .add(offset + HEADER_SIZE)
                            .cast::<PROCESSOR_RELATIONSHIP>(),
                    )
                };
                logical += processor.GroupMask[0].Mask.count_ones();
                for group in 1..processor.GroupCount as usize {
                    let mask_offset = HEADER_SIZE
                        + size_of::<PROCESSOR_RELATIONSHIP>()
                        + (group - 1) * size_of::<GROUP_AFFINITY>();
                    if mask_offset + size_of::<GROUP_AFFINITY>() > size {
                        break;
                    }
                    let affinity = unsafe {
                        std::ptr::read_unaligned(
                            bytes.add(offset + mask_offset).cast::<GROUP_AFFINITY>(),
                        )
                    };
                    logical += affinity.Mask.count_ones();
                }
            }
        }
        offset += size;
    }
    if physical == 0 || logical == 0 {
        return None;
    }
    Some((physical, logical))
}

fn fallback_logical_cores() -> u32 {
    let mut info = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut info) };
    info.dwNumberOfProcessors
}

/// Logical processor count from the OS, used to normalize process CPU% (#71).
pub fn system_logical_cores() -> u32 {
    logical_processor_core_counts()
        .map(|(_, logical)| logical)
        .filter(|logical| *logical > 0)
        .unwrap_or_else(|| fallback_logical_cores().max(1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeSource {
        calls: AtomicUsize,
        fail_first: bool,
    }

    impl CpuInfoSource for FakeSource {
        fn fetch(&self) -> Result<CpuInfoResponse, String> {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            if self.fail_first && call == 1 {
                return Err("registry unavailable".to_owned());
            }
            Ok(sample_response())
        }
    }

    fn sample_response() -> CpuInfoResponse {
        CpuInfoResponse {
            model: "Intel(R) Core(TM) i7-9700K CPU @ 3.60GHz".to_owned(),
            clock_mhz: 3600,
            logical_cores: 8,
            physical_cores: Some(8),
        }
    }

    #[test]
    fn monitor_caches_first_successful_fetch() {
        let source = Arc::new(FakeSource {
            calls: AtomicUsize::new(0),
            fail_first: false,
        });
        let monitor = CpuInfoMonitor::new(source.clone());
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
        let monitor = CpuInfoMonitor::new(source.clone());
        assert_eq!(monitor.get_info().unwrap_err(), "registry unavailable");
        assert_eq!(monitor.get_info().unwrap(), sample_response());
        assert_eq!(source.calls.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn build_cpu_info_defaults_missing_values_and_preserves_unavailable_physical_cores() {
        let info = build_cpu_info(None, None, None, 4);
        assert_eq!(
            info,
            CpuInfoResponse {
                model: String::new(),
                clock_mhz: 0,
                logical_cores: 4,
                physical_cores: None,
            }
        );
    }
}
