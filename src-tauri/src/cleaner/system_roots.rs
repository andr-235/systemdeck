use std::collections::HashMap;

/** Snapshot of environment variables (plain map for deterministic tests). */
pub type Env = HashMap<String, String>;

pub fn process_env() -> Env {
    std::env::vars().collect()
}

/**
 * Valid absolute Windows directory from an env var. Empty, relative, root-only
 * (`C:\`), or values with `.`/`..` segments are treated as corrupted.
 */
pub fn env_dir(env: &Env, name: &str) -> Option<String> {
    let raw = env.get(name)?;
    let normalized = raw
        .trim()
        .replace('/', "\\")
        .trim_end_matches(|c: char| c == '\\' || c.is_whitespace())
        .to_owned();
    let bytes = normalized.as_bytes();
    if bytes.len() <= 3 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\'
    {
        return None;
    }
    let segments: Vec<&str> = normalized.split('\\').collect();
    if segments
        .iter()
        .any(|segment| *segment == "." || *segment == "..")
    {
        return None;
    }
    Some(normalized)
}

/** System directory: %WINDIR%, then %SystemRoot%; null when the value is broken. */
pub fn system_root_dir(env: &Env) -> Option<String> {
    env_dir(env, "WINDIR").or_else(|| env_dir(env, "SystemRoot"))
}

/** Directory for Protected Paths: a broken env never leaves the deny list empty. */
pub fn windows_dir(env: &Env) -> String {
    system_root_dir(env).unwrap_or_else(|| "C:\\Windows".to_owned())
}

/** %LOCALAPPDATA%: null means allowed TEMP roots cannot be derived. */
pub fn local_app_data_dir(env: &Env) -> Option<String> {
    env_dir(env, "LOCALAPPDATA")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::env;

    #[test]
    fn validates_env_dirs_and_falls_back_to_conservative_windows_dir() {
        assert_eq!(
            env_dir(
                &env(&[("LOCALAPPDATA", " C:/Users/alice/AppData/Local/ ")]),
                "LOCALAPPDATA"
            ),
            Some("C:\\Users\\alice\\AppData\\Local".to_owned())
        );
        for broken in [
            "",
            "   ",
            "relative\\path",
            "C:\\",
            "C:\\Users\\..\\alice",
            "C:\\Users\\.\\alice",
            "\\\\server\\share",
        ] {
            assert_eq!(
                env_dir(&env(&[("LOCALAPPDATA", broken)]), "LOCALAPPDATA"),
                None,
                "broken env should be rejected: {broken}"
            );
        }
        assert_eq!(
            system_root_dir(&env(&[("WINDIR", "D:\\Win"), ("SystemRoot", "E:\\Sys")])),
            Some("D:\\Win".to_owned())
        );
        assert_eq!(
            system_root_dir(&env(&[("SystemRoot", "E:\\Sys")])),
            Some("E:\\Sys".to_owned())
        );
        assert_eq!(windows_dir(&env(&[("WINDIR", "bad")])), "C:\\Windows");
    }
}
