use std::path::Path;

use crate::cleaner::paths::{compare_paths_ordinal, is_path_under_root, normalize_cleaner_path};
use crate::cleaner::system_roots::{Env, windows_dir};

/** Explicit deny roots: deny always wins over allow (REQ-004). */
pub fn cleaner_deny_roots(env: &Env) -> Vec<String> {
    let win = windows_dir(env);
    ["System32", "SysWOW64", "WinSxS", "Boot"]
        .iter()
        .map(|name| format!("{win}\\{name}"))
        .collect()
}

fn is_active_application_log(path: &str, active_log: Option<&Path>) -> bool {
    active_log.is_some_and(|log| {
        compare_paths_ordinal(&normalize_cleaner_path(path), &log.to_string_lossy())
            == std::cmp::Ordering::Equal
    })
}

pub fn is_protected_path(path: &str, env: &Env, active_log: Option<&Path>) -> bool {
    if is_active_application_log(path, active_log) {
        return true;
    }
    cleaner_deny_roots(env)
        .iter()
        .any(|root| is_path_under_root(path, root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn env() -> Env {
        HashMap::from([("WINDIR".to_owned(), "D:\\Windows".to_owned())])
    }

    #[test]
    fn protects_deny_roots_and_active_log_but_not_rotations() {
        let env = env();
        let log =
            Path::new("C:\\Users\\alice\\AppData\\Local\\com.systemdeck.app\\logs\\systemdeck.log");
        for path in [
            "D:\\Windows\\System32\\drivers\\etc\\hosts",
            "d:/windows/syswow64/file.dll",
            "D:\\Windows\\WinSxS\\x",
            "D:\\Windows\\Boot\\bcd",
            "C:/Users/alice/AppData/Local/com.systemdeck.app/logs/SYSTEMDECK.LOG",
        ] {
            assert!(is_protected_path(path, &env, Some(log)), "{path}");
        }
        assert!(!is_protected_path(
            "D:\\Windows\\Temp\\old.tmp",
            &env,
            Some(log)
        ));
        assert!(!is_protected_path(
            "C:\\Users\\alice\\AppData\\Local\\com.systemdeck.app\\logs\\systemdeck.log.1",
            &env,
            Some(log)
        ));
    }

    #[test]
    fn broken_windows_env_keeps_conservative_deny_roots() {
        let env = Env::new();
        assert!(is_protected_path(
            "C:\\Windows\\System32\\cmd.exe",
            &env,
            None
        ));
        let roots = cleaner_deny_roots(&env);
        assert_eq!(roots.len(), 4);
        assert!(roots.iter().all(|root| root.starts_with("C:\\Windows\\")));
    }
}
