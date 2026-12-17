use std::io;
use std::sync::{Arc, Mutex, mpsc};
use std::thread;

use serde_json::json;
use tokio::sync::oneshot;
use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::WindowsProgramming::DRIVE_FIXED;
use windows::Win32::UI::Shell::{
    SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHEmptyRecycleBinW, SHQUERYRBINFO,
    SHQueryRecycleBinW,
};
use windows::core::PCWSTR;

use crate::cleaner::recycle_bin::{RecycleShell, RecycleVolumeState};
use crate::util::logger::Logger;

enum WorkerRequest {
    ListVolumes(oneshot::Sender<Result<Vec<String>, String>>),
    Query {
        volume_root: String,
        reply: oneshot::Sender<RecycleVolumeState>,
    },
    Clear {
        volume_root: String,
        reply: oneshot::Sender<Result<(), String>>,
    },
}

/** Long-lived STA thread owning Shell/COM recycle-bin calls, reused for every request. */
pub struct WindowsRecycleShell {
    tx: Mutex<Option<mpsc::Sender<WorkerRequest>>>,
}

fn format_hresult(error: &windows::core::Error) -> String {
    format!("HRESULT 0x{:08X}: {error}", error.code().0 as u32)
}

fn format_hr(hr: windows::core::HRESULT) -> String {
    format!("HRESULT 0x{:08X}", hr.0 as u32)
}

fn valid_volume_root(volume_root: &str) -> bool {
    let bytes = volume_root.as_bytes();
    bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'\\'
}

fn wide_with_nul(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

fn list_volumes_impl(logger: &Logger) -> Result<Vec<String>, String> {
    let mask = unsafe { GetLogicalDrives() };
    if mask == 0 {
        let error = io::Error::last_os_error();
        logger.error(
            "cleaner",
            "recycle shell GetLogicalDrives failed",
            Some(&json!({ "error": error.to_string() })),
        );
        return Err("Shell не смог перечислить тома".to_owned());
    }
    let mut volumes = Vec::new();
    for index in 0..26u8 {
        if mask & (1u32 << index) == 0 {
            continue;
        }
        let letter = (b'A' + index) as char;
        let root = format!("{letter}:\\");
        let wide = wide_with_nul(&root);
        let drive_type = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
        if drive_type == DRIVE_FIXED {
            volumes.push(root);
        }
    }
    Ok(volumes)
}

fn query_impl(volume_root: &str, logger: &Logger) -> RecycleVolumeState {
    if !valid_volume_root(volume_root) {
        return RecycleVolumeState::Unavailable("Некорректный корень тома корзины".to_owned());
    }
    let wide = wide_with_nul(volume_root);
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    let result = unsafe { SHQueryRecycleBinW(PCWSTR(wide.as_ptr()), &mut info) };
    if let Err(error) = result {
        logger.error(
            "cleaner",
            "SHQueryRecycleBinW failed",
            Some(&json!({
                "volumeRoot": volume_root,
                "error": format_hresult(&error)
            })),
        );
        return RecycleVolumeState::Unavailable("Shell отклонил запрос корзины тома".to_owned());
    }
    if info.i64Size < 0 || info.i64NumItems < 0 {
        logger.error(
            "cleaner",
            "SHQueryRecycleBinW returned invalid data",
            Some(&json!({
                "volumeRoot": volume_root,
                "size": info.i64Size,
                "items": info.i64NumItems
            })),
        );
        return RecycleVolumeState::Unavailable(
            "Shell вернул некорректные данные корзины".to_owned(),
        );
    }
    RecycleVolumeState::Ok {
        size_bytes: info.i64Size as u64,
        item_count: info.i64NumItems as u64,
    }
}

fn clear_impl(volume_root: &str, logger: &Logger) -> Result<(), String> {
    if !valid_volume_root(volume_root) {
        return Err("Некорректный корень тома корзины".to_owned());
    }
    let wide = wide_with_nul(volume_root);
    let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;
    let result = unsafe { SHEmptyRecycleBinW(None, PCWSTR(wide.as_ptr()), flags) };
    if let Err(error) = result {
        logger.error(
            "cleaner",
            "SHEmptyRecycleBinW failed",
            Some(&json!({
                "volumeRoot": volume_root,
                "error": format_hresult(&error)
            })),
        );
        return Err("Не удалось очистить корзину".to_owned());
    }
    Ok(())
}

fn handle_request(request: WorkerRequest, logger: &Logger) {
    match request {
        WorkerRequest::ListVolumes(reply) => {
            let _ = reply.send(list_volumes_impl(logger));
        }
        WorkerRequest::Query { volume_root, reply } => {
            let _ = reply.send(query_impl(&volume_root, logger));
        }
        WorkerRequest::Clear { volume_root, reply } => {
            let _ = reply.send(clear_impl(&volume_root, logger));
        }
    }
}

impl WindowsRecycleShell {
    pub fn new(logger: Arc<Logger>) -> Self {
        let (tx, rx) = mpsc::channel::<WorkerRequest>();
        let worker_logger = Arc::clone(&logger);
        let spawned = thread::Builder::new()
            .name("cleaner-recycle-shell".to_owned())
            .spawn(move || {
                let com_hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
                let initialized = com_hr.ok().is_ok();
                if !initialized {
                    worker_logger.error(
                        "cleaner",
                        "CoInitializeEx for recycle shell failed",
                        Some(&json!({ "error": format_hr(com_hr) })),
                    );
                }
                while let Ok(request) = rx.recv() {
                    handle_request(request, &worker_logger);
                }
                if initialized {
                    unsafe { CoUninitialize() };
                }
            });
        if let Err(error) = spawned {
            logger.error(
                "cleaner",
                "recycle shell worker thread failed to start",
                Some(&json!({ "error": error.to_string() })),
            );
            return Self {
                tx: Mutex::new(None),
            };
        }
        Self {
            tx: Mutex::new(Some(tx)),
        }
    }

    fn send(&self, request: WorkerRequest) -> Result<(), String> {
        let guard = self
            .tx
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(tx) = guard.as_ref() else {
            return Err("Shell-поток недоступен".to_owned());
        };
        tx.send(request)
            .map_err(|_| "Shell-поток недоступен".to_owned())
    }
}

impl RecycleShell for WindowsRecycleShell {
    fn list_volumes(&self) -> Result<Vec<String>, String> {
        let (reply, receiver) = oneshot::channel();
        self.send(WorkerRequest::ListVolumes(reply))?;
        receiver
            .blocking_recv()
            .map_err(|_| "Shell-поток недоступен".to_owned())?
    }

    fn query(&self, volume_root: &str) -> RecycleVolumeState {
        let (reply, receiver) = oneshot::channel();
        if let Err(reason) = self.send(WorkerRequest::Query {
            volume_root: volume_root.to_owned(),
            reply,
        }) {
            return RecycleVolumeState::Unavailable(reason);
        }
        match receiver.blocking_recv() {
            Ok(state) => state,
            Err(_) => RecycleVolumeState::Unavailable("Shell-поток недоступен".to_owned()),
        }
    }

    fn clear(&self, volume_root: &str) -> Result<(), String> {
        let (reply, receiver) = oneshot::channel();
        self.send(WorkerRequest::Clear {
            volume_root: volume_root.to_owned(),
            reply,
        })?;
        receiver
            .blocking_recv()
            .map_err(|_| "Shell-поток недоступен".to_owned())?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_volume_root_before_win32_calls() {
        assert!(valid_volume_root("C:\\"));
        assert!(!valid_volume_root("C:"));
        assert!(!valid_volume_root(""));
        assert!(!valid_volume_root("1:\\"));
        assert_eq!(
            wide_with_nul("C:\\"),
            vec![b'C' as u16, b':' as u16, b'\\' as u16, 0]
        );
    }
}
