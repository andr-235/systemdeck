/// Parity with Electron `PROTECTED_PROCESS_NAMES` (ADR 0011): exact, case-sensitive
/// names classified in Main only; Renderer just reads the `protected` flag.
const PROTECTED_PROCESS_NAMES: [&str; 12] = [
    "System Idle Process",
    "System",
    "Registry",
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsm.exe",
    "svchost.exe",
    "dwm.exe",
];

pub fn classify_protected_process_name(name: Option<&str>) -> bool {
    name.filter(|value| !value.is_empty())
        .is_some_and(|value| PROTECTED_PROCESS_NAMES.contains(&value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_core_system_processes_as_protected() {
        for name in [
            "System Idle Process",
            "System",
            "Registry",
            "smss.exe",
            "csrss.exe",
            "wininit.exe",
            "winlogon.exe",
            "services.exe",
            "lsass.exe",
            "lsm.exe",
            "svchost.exe",
            "dwm.exe",
        ] {
            assert!(classify_protected_process_name(Some(name)), "{name}");
        }
    }

    #[test]
    fn does_not_mark_user_processes_or_missing_names_as_protected() {
        assert!(!classify_protected_process_name(Some("chrome.exe")));
        assert!(!classify_protected_process_name(Some("LSASS.EXE")));
        assert!(!classify_protected_process_name(Some("")));
        assert!(!classify_protected_process_name(None));
    }
}
