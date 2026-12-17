// PROTOTYPE for issue #85: direct Windows API probes. Throwaway.
use serde_json::{Value, json};
use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::os::windows::fs::MetadataExt;
use std::path::Path;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HWND};
use windows::Win32::Globalization::{GetACP, GetUserDefaultUILanguage};
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Performance::{
    PDH_FMT_COUNTERVALUE, PDH_FMT_DOUBLE, PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddCounterW,
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhExpandWildCardPathW,
    PdhGetFormattedCounterValue, PdhOpenQueryW,
};
use windows::Win32::System::SystemInformation::{
    FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable, GetSystemInfo, SYSTEM_INFO,
};
use windows::Win32::System::Threading::{
    ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetCurrentProcess, OpenProcess,
    PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Shell::{
    SHEmptyRecycleBinW, SHERB_NOCONFIRMATION, SHERB_NOPROGRESSUI, SHERB_NOSOUND, SHQUERYRBINFO,
    SHQueryRecycleBinW,
};
use windows::Wdk::System::Threading::{NtQueryInformationProcess, PROCESSINFOCLASS};
use windows::core::{PCWSTR, PWSTR};

fn wide(s: &str) -> Vec<u16> {
    std::ffi::OsStr::new(s)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn pcwstr(s: &[u16]) -> PCWSTR {
    PCWSTR(s.as_ptr())
}

fn hr_hex(hr: windows::core::HRESULT) -> String {
    format!("0x{:08X}", hr.0 as u32)
}

fn hr_result_hex(r: &windows::core::Result<()>) -> String {
    match r {
        Ok(()) => "0x00000000".to_string(),
        Err(e) => format!("0x{:08X}", e.code().0 as u32),
    }
}

// ---------- Reparse points ----------

fn describe_path(path: &Path) -> Value {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => {
            let ft = meta.file_type();
            let attrs = meta.file_attributes();
            json!({
                "path": path.display().to_string(),
                "exists": true,
                "is_symlink": ft.is_symlink(),
                "is_dir": ft.is_dir(),
                "is_file": ft.is_file(),
                "file_attributes": format!("0x{attrs:08X}"),
                "has_REPARSE_POINT": (attrs & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0,
            })
        }
        Err(e) => json!({
            "path": path.display().to_string(),
            "error": e.to_string(),
        }),
    }
}

pub fn probe_reparse() -> Value {
    let root = std::env::temp_dir().join(format!("sd-proto-reparse-{}", std::process::id()));
    let target_dir = root.join("target_dir");
    let target_file = root.join("target_file.txt");
    let junction = root.join("junction_dir");
    let symlink = root.join("symlink_file.txt");
    let hardlink = root.join("hardlink_file.txt");
    let _ = std::fs::create_dir_all(&target_dir);
    let _ = std::fs::write(&target_file, "prototype");

    // Junction via mklink /J (works without elevation).
    let junction_status = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target_dir)
        .output();
    let junction_create = match junction_status {
        Ok(o) => json!({
            "success": o.status.success(),
            "stdout": String::from_utf8_lossy(&o.stdout).trim().to_string(),
            "stderr": String::from_utf8_lossy(&o.stderr).trim().to_string(),
        }),
        Err(e) => json!({ "error": e.to_string() }),
    };

    // Symlink may need admin/developer mode.
    let symlink_create = match std::os::windows::fs::symlink_file(&target_file, &symlink) {
        Ok(()) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e.to_string(), "kind": format!("{:?}", e.kind()) }),
    };

    let hardlink_create = match std::fs::hard_link(&target_file, &hardlink) {
        Ok(()) => json!({ "success": true }),
        Err(e) => json!({ "success": false, "error": e.to_string() }),
    };

    let mut items = vec![
        ("junction", describe_path(&junction)),
        ("symlink", describe_path(&symlink)),
        ("hardlink_control", describe_path(&hardlink)),
        ("plain_file_control", describe_path(&target_file)),
        ("known_junction_users_all", describe_path(Path::new("C:\\Users\\All Users"))),
    ];

    // AppExecLink reparse points bundled with Windows.
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        let apps = Path::new(&local).join("Microsoft").join("WindowsApps");
        if let Ok(rd) = std::fs::read_dir(&apps) {
            let mut found = 0;
            for entry in rd.flatten() {
                if found >= 3 {
                    break;
                }
                let p = entry.path();
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe")) {
                    items.push(("app_exec_link", describe_path(&p)));
                    found += 1;
                }
            }
            if found == 0 {
                items.push(("app_exec_link", json!({"note": "no .exe entries in WindowsApps"})));
            }
        }
    }

    // Cloud placeholders: only if a OneDrive folder exists locally.
    let mut cloud_found = false;
    if let Ok(one) = std::env::var("OneDrive") {
        let dir = Path::new(&one);
        if dir.is_dir() {
            if let Ok(rd) = std::fs::read_dir(dir) {
                for entry in rd.flatten().take(50) {
                    let p = entry.path();
                    if let Ok(meta) = std::fs::symlink_metadata(&p) {
                        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
                            items.push(("cloud_or_onedrive_reparse", describe_path(&p)));
                            cloud_found = true;
                            break;
                        }
                    }
                }
            }
        }
    }
    if !cloud_found {
        items.push(("cloud_placeholder", json!({"note": "no OneDrive reparse point found on this machine"})));
    }

    // Cleanup: remove junction itself first (never recurse through it).
    let _ = std::fs::remove_dir(&junction);
    let _ = std::fs::remove_dir_all(&root);

    let mut out = serde_json::Map::new();
    out.insert("fixture_dir".into(), json!(root.display().to_string()));
    out.insert("junction_create".into(), junction_create);
    out.insert("symlink_create".into(), symlink_create);
    out.insert("hardlink_create".into(), hardlink_create);
    for (name, val) in items {
        out.entry(name.to_string()).or_insert(val);
    }
    Value::Object(out)
}

// ---------- Windows metrics / PDH / firmware / command line ----------

fn pdh_status_string(status: u32) -> String {
    format!("0x{status:08X}")
}

fn expand_wildcard(path: &str) -> Value {
    let w = wide(path);
    let mut len = 0u32;
    let st = unsafe { PdhExpandWildCardPathW(PCWSTR::null(), pcwstr(&w), None, &mut len, 0) };
    if st != PDH_MORE_DATA && st != 0 {
        return json!({ "status": pdh_status_string(st), "expanded": 0 });
    }
    if len == 0 {
        return json!({ "status": pdh_status_string(st), "expanded": 0 });
    }
    let mut buf = vec![0u16; len as usize];
    let st2 = unsafe {
        PdhExpandWildCardPathW(
            PCWSTR::null(),
            pcwstr(&w),
            Some(PWSTR(buf.as_mut_ptr())),
            &mut len,
            0,
        )
    };
    let mut paths = Vec::new();
    let mut start = 0usize;
    while start < buf.len() {
        let end = buf[start..].iter().position(|&c| c == 0).map(|p| start + p);
        match end {
            Some(e) if e > start => {
                paths.push(String::from_utf16_lossy(&buf[start..e]));
                start = e + 1;
            }
            Some(_) => break,
            None => break,
        }
    }
    json!({ "status": pdh_status_string(st2), "expanded": paths.len(), "sample": paths.into_iter().take(3).collect::<Vec<_>>() })
}

fn probe_pdh() -> Value {
    let mut query = PDH_HQUERY::default();
    let st_open = unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut query) };
    if st_open != 0 {
        return json!({ "open_status": pdh_status_string(st_open) });
    }

    let mut idle_counter = PDH_HCOUNTER::default();
    let en_path = wide(r"\Processor(_Total)\% Idle Time");
    let st_en = unsafe { PdhAddEnglishCounterW(query, pcwstr(&en_path), 0, &mut idle_counter) };

    let mut local_counter = PDH_HCOUNTER::default();
    let ru_path = wide(r"\Процессор(_Total)\% загруженности");
    let st_ru = unsafe { PdhAddCounterW(query, pcwstr(&ru_path), 0, &mut local_counter) };

    let mut en_ascii_counter = PDH_HCOUNTER::default();
    let st_en_ascii = unsafe { PdhAddCounterW(query, pcwstr(&en_path), 0, &mut en_ascii_counter) };

    let st_collect1 = unsafe { PdhCollectQueryData(query) };
    std::thread::sleep(Duration::from_millis(500));
    let st_collect2 = unsafe { PdhCollectQueryData(query) };

    let mut value = PDH_FMT_COUNTERVALUE::default();
    let st_value = if st_en == 0 {
        unsafe { PdhGetFormattedCounterValue(idle_counter, PDH_FMT_DOUBLE, None, &mut value) }
    } else {
        u32::MAX
    };

    let mut gpu_counter = PDH_HCOUNTER::default();
    let gpu_path = wide(r"\GPU Engine(*)\Utilization Percentage");
    let st_gpu_add = unsafe { PdhAddEnglishCounterW(query, pcwstr(&gpu_path), 0, &mut gpu_counter) };

    let mut net_counter = PDH_HCOUNTER::default();
    let net_path = wide(r"\Network Interface(*)\Bytes Received/sec");
    let st_net_add = unsafe { PdhAddEnglishCounterW(query, pcwstr(&net_path), 0, &mut net_counter) };

    let _ = unsafe { PdhCloseQuery(query) };

    json!({
        "open_status": pdh_status_string(st_open),
        "english_processor_total_idle_add": pdh_status_string(st_en),
        "localized_counter_with_english_path_add": pdh_status_string(st_en_ascii),
        "localized_ru_path_add": pdh_status_string(st_ru),
        "collect1": pdh_status_string(st_collect1),
        "collect2": pdh_status_string(st_collect2),
        "english_idle_value_status": pdh_status_string(st_value),
        "english_idle_value_double": if st_value == 0 { json!(unsafe { value.Anonymous.doubleValue }) } else { Value::Null },
        "wildcard_gpu_add_english": pdh_status_string(st_gpu_add),
        "wildcard_net_add_english": pdh_status_string(st_net_add),
        "expand_gpu_engine": expand_wildcard(r"\GPU Engine(*)\Utilization Percentage"),
        "expand_network_interface": expand_wildcard(r"\Network Interface(*)\Bytes Received/sec"),
        "expand_processor": expand_wildcard(r"\Processor(*)\% Idle Time"),
    })
}

fn probe_firmware() -> Value {
    let provider = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    let size = unsafe { GetSystemFirmwareTable(provider, 0, None) };
    if size == 0 {
        return json!({ "success": false, "error": "size 0 (access denied or unsupported)" });
    }
    let mut buf = vec![0u8; size as usize];
    let got = unsafe { GetSystemFirmwareTable(provider, 0, Some(&mut buf[..])) };
    let hex: String = buf.iter().take(16).map(|b| format!("{b:02X}")).collect();
    json!({
        "success": got > 0,
        "required_bytes": size,
        "got_bytes": got,
        "first_16_bytes_hex": hex,
    })
}

fn read_unicode_string_from_buf(buf: &[u8]) -> Option<String> {
    if buf.len() < 16 {
        return None;
    }
    let len = u16::from_le_bytes([buf[0], buf[1]]) as usize;
    let ptr = usize::from_le_bytes(buf[8..16].try_into().ok()?) as *const u16;
    if ptr.is_null() || len == 0 || len % 2 != 0 {
        return Some(String::new());
    }
    let slice = unsafe { std::slice::from_raw_parts(ptr, len / 2) };
    Some(String::from_utf16_lossy(slice))
}

fn query_command_line(pid: u32) -> Value {
    let is_self = pid == std::process::id();
    let handle = if is_self {
        unsafe { GetCurrentProcess() }
    } else {
        match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) } {
            Ok(h) => h,
            Err(e) => return json!({ "pid": pid, "open_error": e.to_string() }),
        }
    };
    let class = PROCESSINFOCLASS(60); // ProcessCommandLineInformation
    let mut needed = 0u32;
    let st1 = unsafe {
        NtQueryInformationProcess(handle, class, std::ptr::null_mut(), 0, &mut needed)
    };
    let cap = if needed > 0 { needed as usize } else { 4096 };
    let mut buf = vec![0u8; cap];
    let mut returned = 0u32;
    let st2 = unsafe {
        NtQueryInformationProcess(
            handle,
            class,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            &mut returned,
        )
    };
    if !is_self {
        let _ = unsafe { CloseHandle(handle) };
    }
    let ok = st2.0 >= 0;
    let text = if ok {
        read_unicode_string_from_buf(&buf[..returned.max(16) as usize])
    } else {
        None
    };
    json!({
        "pid": pid,
        "first_status": format!("0x{:08X}", st1.0 as u32),
        "second_status": format!("0x{:08X}", st2.0 as u32),
        "required": needed,
        "returned": returned,
        "command_line": text,
    })
}

fn find_explorer_pid() -> Option<u32> {
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut pid = None;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let name = String::from_utf16_lossy(
                    &entry.szExeFile[..entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len())],
                );
                if name.eq_ignore_ascii_case("explorer.exe") {
                    pid = Some(entry.th32ProcessID);
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        pid
    }
}

pub fn probe_windows() -> Value {
    let ui = unsafe { GetUserDefaultUILanguage() };
    let acp = unsafe { GetACP() };
    let mut si = SYSTEM_INFO::default();
    unsafe { GetSystemInfo(&mut si) };
    let active = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };

    let mut cmdlines = vec![query_command_line(std::process::id())];
    match find_explorer_pid() {
        Some(pid) => cmdlines.push(query_command_line(pid)),
        None => cmdlines.push(json!({ "note": "explorer.exe not found" })),
    }

    json!({
        "ui_language_langid": format!("0x{ui:04X}"),
        "acp": acp,
        "dwNumberOfProcessors_GetSystemInfo": si.dwNumberOfProcessors,
        "GetActiveProcessorCount_ALL_GROUPS": active,
        "machine_has_more_than_64_logical_cpus": active > 64,
        "pdh": probe_pdh(),
        "firmware_RSMB": probe_firmware(),
        "command_line_probe": cmdlines,
    })
}

// ---------- Recycle bin ----------

pub fn probe_recycle() -> Value {
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    let hr_query = unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) };
    let query_ok = hr_query.is_ok();

    let mut bad_info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        i64Size: 0,
        i64NumItems: 0,
    };
    let bad_path = wide(r"Z:\");
    let hr_bad_path = unsafe { SHQueryRecycleBinW(pcwstr(&bad_path), &mut bad_info) };

    let items = info.i64NumItems;
    let flags = SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND;

    let empty_result = if query_ok && items == 0 {
        let bg = std::thread::spawn(move || {
            let hr = unsafe { SHEmptyRecycleBinW(None::<HWND>, PCWSTR::null(), flags) };
            json!({
                "thread": "fresh background thread, no COM init",
                "hresult": hr_result_hex(&hr),
                "success": hr.is_ok(),
            })
        })
        .join();

        let sta = std::thread::spawn(move || {
            let coinit = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
            let coinit_hr = hr_hex(coinit);
            let hr = unsafe { SHEmptyRecycleBinW(None::<HWND>, PCWSTR::null(), flags) };
            unsafe { CoUninitialize() };
            json!({
                "thread": "background STA thread",
                "coinit": coinit_hr,
                "hresult": hr_result_hex(&hr),
                "success": hr.is_ok(),
            })
        })
        .join();

        json!({
            "executed": true,
            "background_mta_no_com_init": bg.ok(),
            "background_sta": sta.ok(),
        })
    } else {
        json!({
            "executed": false,
            "reason": if !query_ok { "SHQueryRecycleBinW failed; refusing to empty" } else { "recycle bin is not empty; refusing destructive call" },
        })
    };

    json!({
        "query_hresult": hr_result_hex(&hr_query),
        "query_success": query_ok,
        "items": info.i64NumItems,
        "size_bytes": info.i64Size,
        "invalid_path_Z_hresult": hr_result_hex(&hr_bad_path),
        "empty_bin_call": empty_result,
    })
}
