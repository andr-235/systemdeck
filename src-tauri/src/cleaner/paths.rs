use std::cmp::Ordering;
use std::path::Path;

pub fn normalize_cleaner_path(path: &str) -> String {
    let replaced = path.replace('/', "\\");
    replaced.trim_end_matches('\\').to_owned()
}

fn compare_wide(left: &[u16], right: &[u16]) -> Ordering {
    if left == right {
        return Ordering::Equal;
    }
    use windows::Win32::Globalization::{CSTR_GREATER_THAN, CSTR_LESS_THAN, CompareStringOrdinal};
    // SAFETY: CompareStringOrdinal reads both UTF-16 slices during the call only.
    let result = unsafe { CompareStringOrdinal(left, right, true) };
    if result == CSTR_LESS_THAN {
        Ordering::Less
    } else if result == CSTR_GREATER_THAN {
        Ordering::Greater
    } else {
        Ordering::Equal
    }
}

pub fn compare_paths_ordinal(left: &str, right: &str) -> Ordering {
    let left_wide: Vec<u16> = normalize_cleaner_path(left).encode_utf16().collect();
    let right_wide: Vec<u16> = normalize_cleaner_path(right).encode_utf16().collect();
    compare_wide(&left_wide, &right_wide)
}

fn starts_with_ordinal(path: &str, prefix: &str) -> bool {
    let path_wide: Vec<u16> = path.encode_utf16().collect();
    let prefix_wide: Vec<u16> = prefix.encode_utf16().collect();
    if path_wide.len() < prefix_wide.len() {
        return false;
    }
    compare_wide(&path_wide[..prefix_wide.len()], &prefix_wide) == Ordering::Equal
}

/** Strictly under root at a path-component boundary (the root itself is excluded). */
pub fn is_path_strictly_under_root(path: &str, root: &str) -> bool {
    let file = normalize_cleaner_path(path);
    let base = normalize_cleaner_path(root);
    if base.is_empty() {
        return false;
    }
    starts_with_ordinal(&file, &format!("{base}\\"))
}

/** Under root or equal to it at a path-component boundary. */
pub fn is_path_under_root(path: &str, root: &str) -> bool {
    let file = normalize_cleaner_path(path);
    let base = normalize_cleaner_path(root);
    compare_wide(
        &file.encode_utf16().collect::<Vec<_>>(),
        &base.encode_utf16().collect::<Vec<_>>(),
    ) == Ordering::Equal
        || is_path_strictly_under_root(&file, &base)
}

/** Deduplicate exact/nested allow roots while preserving the first occurrence. */
pub fn dedupe_roots(roots: &[String]) -> Vec<String> {
    let keys: Vec<String> = roots
        .iter()
        .map(|root| normalize_cleaner_path(root))
        .collect();
    let mut kept = Vec::new();
    for (index, root) in roots.iter().enumerate() {
        let covered = keys.iter().enumerate().any(|(other_index, key)| {
            if other_index == index {
                return false;
            }
            if compare_paths_ordinal(key, &keys[index]) == Ordering::Equal {
                return other_index < index;
            }
            is_path_strictly_under_root(root, &roots[other_index])
        });
        if !covered {
            kept.push(root.clone());
        }
    }
    kept
}

pub fn join_cleaner_path(dir: &str, name: &str) -> String {
    if dir.ends_with('\\') {
        format!("{dir}{name}")
    } else {
        format!("{dir}\\{name}")
    }
}

pub fn path_parent_string(path: &Path) -> Option<String> {
    path.parent()
        .map(|parent| parent.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_paths_case_insensitively_at_component_boundary() {
        assert!(is_path_under_root("C:\\Windows\\System32", "c:\\windows"));
        assert!(is_path_strictly_under_root(
            "C:/Users/Alice/Temp/x.tmp",
            "c:\\users\\alice\\temp"
        ));
        assert!(!is_path_strictly_under_root("C:\\Windows", "C:\\Windows"));
        assert!(!is_path_under_root("C:\\WindowsOld", "C:\\Windows"));
        assert!(!is_path_strictly_under_root(
            "C:\\Windows\\System32",
            "C:\\Windows\\Sys"
        ));
        assert!(is_path_under_root("C:\\Temp\\", "c:\\temp"));
        assert_eq!(
            compare_paths_ordinal("C:\\Users\\A\\FILE.TXT", "c:/users/a/file.txt/"),
            Ordering::Equal
        );
    }

    #[test]
    fn dedupes_exact_and_nested_roots_preserving_order() {
        let roots = vec![
            "C:\\Temp\\Nested".to_owned(),
            "C:\\Temp".to_owned(),
            "c:\\temp".to_owned(),
            "C:\\Other".to_owned(),
            "C:\\Temp\\Deeper".to_owned(),
        ];
        assert_eq!(
            dedupe_roots(&roots),
            vec!["C:\\Temp".to_owned(), "C:\\Other".to_owned()]
        );
    }

    #[test]
    fn normalizes_and_joins_cleaner_paths() {
        assert_eq!(
            normalize_cleaner_path("C:/Users/Alice/Temp///"),
            "C:\\Users\\Alice\\Temp"
        );
        assert_eq!(join_cleaner_path("C:\\Temp", "a.tmp"), "C:\\Temp\\a.tmp");
        assert_eq!(join_cleaner_path("C:\\Temp\\", "a.tmp"), "C:\\Temp\\a.tmp");
    }
}
