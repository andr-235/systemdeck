use crate::cleaner::paths::{compare_paths_ordinal, dedupe_roots, is_path_strictly_under_root};
use crate::cleaner::system_roots::{Env, env_dir, local_app_data_dir, system_root_dir};

/** Base confirmed user TEMP root: %LOCALAPPDATA%\Temp. */
pub fn user_temp_base(env: &Env) -> Option<String> {
    local_app_data_dir(env).map(|local| format!("{local}\\Temp"))
}

fn accepted_temp_var(value: &str, base: &str) -> bool {
    compare_paths_ordinal(value, base) == std::cmp::Ordering::Equal
        || is_path_strictly_under_root(value, base)
}

/** Confirmed allow roots for user-temp: base plus valid %TEMP%/%TMP%, deduped. */
pub fn user_temp_roots(env: &Env) -> Vec<String> {
    let Some(base) = user_temp_base(env) else {
        return Vec::new();
    };
    let mut roots = vec![base.clone()];
    for name in ["TEMP", "TMP"] {
        if let Some(value) = env_dir(env, name)
            && accepted_temp_var(&value, &base)
        {
            roots.push(value);
        }
    }
    dedupe_roots(&roots)
}

/** Allow root for windows-temp from %WINDIR%/%SystemRoot%. */
pub fn windows_temp_root(env: &Env) -> Option<String> {
    system_root_dir(env).map(|win| format!("{win}\\Temp"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::test_support::env;

    #[test]
    fn accepts_temp_only_inside_confirmed_base_and_dedupes_nested_roots() {
        let snapshot = env(&[
            ("LOCALAPPDATA", "C:\\Users\\alice\\AppData\\Local"),
            ("TEMP", "C:\\Users\\alice\\AppData\\Local\\Temp\\Nested"),
            ("TMP", "C:\\Users\\alice\\AppData\\Local\\Temp"),
        ]);
        assert_eq!(
            user_temp_roots(&snapshot),
            vec!["C:\\Users\\alice\\AppData\\Local\\Temp".to_owned()]
        );

        let outside = env(&[
            ("LOCALAPPDATA", "C:\\Users\\alice\\AppData\\Local"),
            ("TEMP", "C:\\Windows\\Temp"),
            ("TMP", "C:\\Users\\alice\\AppData\\Local\\Temp2"),
        ]);
        assert_eq!(
            user_temp_roots(&outside),
            vec!["C:\\Users\\alice\\AppData\\Local\\Temp".to_owned()]
        );
    }

    #[test]
    fn windows_temp_comes_from_system_root_and_is_absent_when_broken() {
        assert_eq!(
            windows_temp_root(&env(&[("WINDIR", "D:\\Windows")])),
            Some("D:\\Windows\\Temp".to_owned())
        );
        assert_eq!(
            windows_temp_root(&env(&[("SystemRoot", "D:/Win")])),
            Some("D:\\Win\\Temp".to_owned())
        );
        assert_eq!(windows_temp_root(&env(&[("WINDIR", "")])), None);
        assert_eq!(
            user_temp_roots(&env(&[("LOCALAPPDATA", "..\\bad")])),
            Vec::<String>::new()
        );
    }
}
