use std::sync::Arc;

use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDriveStringsW, GetVolumeInformationW,
};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::core::PCWSTR;

use crate::monitoring::snapshot::DiskVolumeMetrics;
use crate::util::math::{non_empty, percent_from};

pub trait DiskVolumeSource: Send + Sync {
    fn read(&self) -> Result<Vec<DiskVolumeMetrics>, String>;
}

pub struct DiskMonitor {
    source: Arc<dyn DiskVolumeSource>,
}

impl DiskMonitor {
    pub fn new(source: Arc<dyn DiskVolumeSource>) -> Self {
        Self { source }
    }

    pub fn read(&self) -> Vec<DiskVolumeMetrics> {
        self.source.read().unwrap_or_default()
    }
}

pub struct WindowsDiskVolumeSource;

impl DiskVolumeSource for WindowsDiskVolumeSource {
    fn read(&self) -> Result<Vec<DiskVolumeMetrics>, String> {
        read_disk_volumes()
    }
}

pub fn parse_mount_points(buffer: &[u16]) -> Vec<String> {
    let mut roots = Vec::new();
    let mut start = 0usize;
    for (index, unit) in buffer.iter().enumerate() {
        if *unit == 0 {
            if index > start {
                roots.push(String::from_utf16_lossy(&buffer[start..index]));
            }
            start = index + 1;
        }
    }
    if start < buffer.len() {
        roots.push(String::from_utf16_lossy(&buffer[start..]));
    }
    roots
}

pub fn filter_fixed_mounts(mounts: Vec<(String, u32)>) -> Vec<String> {
    mounts
        .into_iter()
        .filter(|(_, drive_type)| *drive_type == DRIVE_FIXED)
        .map(|(root, _)| root)
        .collect()
}

pub fn build_disk_volume(
    id: &str,
    name: Option<String>,
    file_system: Option<String>,
    total: Option<u64>,
    free: Option<u64>,
) -> Option<DiskVolumeMetrics> {
    let total = total?;
    let used = free.map(|free_bytes| total.saturating_sub(free_bytes));
    let percent = used.map(|used_bytes| percent_from(total, used_bytes));
    Some(DiskVolumeMetrics {
        id: id.to_owned(),
        name: name.as_deref().and_then(|value| non_empty(Some(value))),
        file_system: file_system
            .as_deref()
            .and_then(|value| non_empty(Some(value))),
        total,
        used,
        free,
        percent,
    })
}

fn read_disk_volumes() -> Result<Vec<DiskVolumeMetrics>, String> {
    let needed = unsafe { GetLogicalDriveStringsW(None) };
    if needed == 0 {
        return Err("GetLogicalDriveStringsW failed".to_owned());
    }
    let mut buffer = vec![0u16; needed as usize + 1];
    let written = unsafe { GetLogicalDriveStringsW(Some(&mut buffer)) };
    if written == 0 {
        return Err("GetLogicalDriveStringsW failed".to_owned());
    }
    buffer.truncate((written as usize).min(buffer.len()));

    let mounts: Vec<(String, u32)> = parse_mount_points(&buffer)
        .into_iter()
        .map(|root| {
            let wide = wide_null(&root);
            let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            (root, drive_type)
        })
        .collect();

    let mut volumes = Vec::new();
    for root in filter_fixed_mounts(mounts) {
        let wide = wide_null(&root);
        let root_ptr = PCWSTR(wide.as_ptr());
        let mut total = 0u64;
        let mut free = 0u64;
        if unsafe { GetDiskFreeSpaceExW(root_ptr, None, Some(&mut total), Some(&mut free)) }
            .is_err()
        {
            continue;
        }
        let mut name_buffer = [0u16; 261];
        let mut file_system_buffer = [0u16; 261];
        let has_info = unsafe {
            GetVolumeInformationW(
                root_ptr,
                Some(&mut name_buffer),
                None,
                None,
                None,
                Some(&mut file_system_buffer),
            )
        }
        .is_ok();
        let (name, file_system) = if has_info {
            (
                wide_buffer_to_string(&name_buffer),
                wide_buffer_to_string(&file_system_buffer),
            )
        } else {
            (None, None)
        };
        let id = root.trim_end_matches('\\');
        if let Some(volume) = build_disk_volume(id, name, file_system, Some(total), Some(free)) {
            volumes.push(volume);
        }
    }
    Ok(volumes)
}

fn wide_null(text: &str) -> Vec<u16> {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    wide
}

fn wide_buffer_to_string(buffer: &[u16]) -> Option<String> {
    let length = buffer
        .iter()
        .position(|unit| *unit == 0)
        .unwrap_or(buffer.len());
    let text = String::from_utf16_lossy(&buffer[..length]);
    non_empty(Some(text.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeSource {
        result: Result<Vec<DiskVolumeMetrics>, String>,
    }

    impl DiskVolumeSource for FakeSource {
        fn read(&self) -> Result<Vec<DiskVolumeMetrics>, String> {
            self.result.clone()
        }
    }

    fn volume() -> DiskVolumeMetrics {
        DiskVolumeMetrics {
            id: "C:".to_owned(),
            name: Some("System".to_owned()),
            file_system: Some("NTFS".to_owned()),
            total: 239_934_107_648,
            used: Some(89_867_923_456),
            free: Some(150_066_184_192),
            percent: Some(37.5),
        }
    }

    #[test]
    fn maps_volume_fields_and_unavailable_values() {
        assert_eq!(
            build_disk_volume(
                "C:",
                Some("".to_owned()),
                Some("NTFS".to_owned()),
                Some(239_934_107_648),
                Some(150_066_184_192),
            ),
            Some(DiskVolumeMetrics {
                id: "C:".to_owned(),
                name: None,
                file_system: Some("NTFS".to_owned()),
                total: 239_934_107_648,
                used: Some(89_867_923_456),
                free: Some(150_066_184_192),
                percent: Some(37.5),
            })
        );

        let without_free =
            build_disk_volume("D:", Some(" ".to_owned()), None, Some(1000), None).unwrap();
        assert_eq!(without_free.name, None);
        assert_eq!(without_free.file_system, None);
        assert_eq!(without_free.used, None);
        assert_eq!(without_free.percent, None);

        assert_eq!(build_disk_volume("Z:", None, None, None, Some(1)), None);
        let over_free = build_disk_volume("E:", None, None, Some(100), Some(200)).unwrap();
        assert_eq!(over_free.used, Some(0));
        assert_eq!(over_free.percent, Some(0.0));
    }

    #[test]
    fn parses_mount_points_and_keeps_only_fixed_drives() {
        let buffer: Vec<u16> = "C:\\\0D:\\\0E:\\\0\0".encode_utf16().collect();
        let mounts = parse_mount_points(&buffer);
        assert_eq!(mounts, vec!["C:\\", "D:\\", "E:\\"]);
        let filtered = filter_fixed_mounts(vec![
            ("C:\\".to_owned(), DRIVE_FIXED),
            ("D:\\".to_owned(), 2),
            ("E:\\".to_owned(), 4),
            ("F:\\".to_owned(), 5),
            ("G:\\".to_owned(), 6),
        ]);
        assert_eq!(filtered, vec!["C:\\"]);
    }

    #[test]
    fn monitor_returns_volumes_from_source_and_falls_back_on_error() {
        let monitor = DiskMonitor::new(Arc::new(FakeSource {
            result: Ok(vec![volume()]),
        }));
        assert_eq!(monitor.read(), vec![volume()]);

        let failing = DiskMonitor::new(Arc::new(FakeSource {
            result: Err("enumerate failed".to_owned()),
        }));
        assert!(failing.read().is_empty());
    }

    #[test]
    fn disk_volume_mirrors_shared_contract_json() {
        assert_eq!(
            serde_json::to_string(&volume()).unwrap(),
            r#"{"id":"C:","name":"System","fileSystem":"NTFS","total":239934107648,"used":89867923456,"free":150066184192,"percent":37.5}"#
        );
    }
}
