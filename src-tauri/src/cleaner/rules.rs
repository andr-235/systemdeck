use std::path::Path;

use crate::cleaner::contracts::{CleanupBrowser, CleanupCacheKind, CleanupCategory};
use crate::cleaner::paths::{
    compare_paths_ordinal, dedupe_roots, is_path_strictly_under_root, normalize_cleaner_path,
    path_parent_string,
};
use crate::cleaner::system_roots::{Env, local_app_data_dir};
use crate::cleaner::temp_roots::{user_temp_roots, windows_temp_root};

/** Age threshold for TEMP categories: young/active files are not candidates. */
pub const TEMP_MIN_AGE_HOURS: u64 = 24;

/** Age threshold for rotated SystemDeck logs: fresh rotations stay for diagnostics. */
pub const LOG_MIN_AGE_HOURS: u64 = 24;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilePattern {
    Temp,
    RotatedLog,
    ThumbnailCache,
    Any,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFileRule {
    pub category: CleanupCategory,
    pub allow_root: String,
    pub pattern: Option<FilePattern>,
    pub min_age_hours: Option<u64>,
    pub browser: Option<CleanupBrowser>,
    pub profile: Option<String>,
    pub cache_kind: Option<CleanupCacheKind>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupRule {
    File(CleanupFileRule),
    RecycleVolume,
}

/** Exactly a volume recycle-bin root: nested paths and prefix lookalikes do not match. */
pub fn is_recycle_volume_path(path: &str) -> bool {
    let normalized = normalize_cleaner_path(path);
    let bytes = normalized.as_bytes();
    if bytes.len() != 15 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || bytes[2] != b'\\'
    {
        return false;
    }
    compare_paths_ordinal(&normalized[3..], "$recycle.bin") == std::cmp::Ordering::Equal
}

fn ends_with_ascii_ci(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text
            .get(text.len() - suffix.len()..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case(suffix))
}

fn matches_temp_pattern(path: &str) -> bool {
    let normalized = normalize_cleaner_path(path);
    normalized.starts_with('~')
        || [".tmp", ".temp", ".log", ".bak"]
            .iter()
            .any(|extension| ends_with_ascii_ci(&normalized, extension))
}

fn last_segment(path: &str) -> Option<String> {
    let normalized = normalize_cleaner_path(path);
    let (before, segment) = normalized.rsplit_once('\\')?;
    if before.is_empty() {
        None
    } else {
        Some(segment.to_owned())
    }
}

fn matches_rotated_log_pattern(path: &str) -> bool {
    let Some(segment) = last_segment(path) else {
        return false;
    };
    let prefix_len = "systemdeck.log.".len();
    if segment.len() <= prefix_len
        || !segment
            .get(..prefix_len)
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case("systemdeck.log."))
    {
        return false;
    }
    segment[prefix_len..]
        .bytes()
        .all(|byte| byte.is_ascii_digit())
}

fn matches_thumbnail_pattern(path: &str) -> bool {
    let Some(segment) = last_segment(path) else {
        return false;
    };
    segment
        .get(.."thumbcache_".len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("thumbcache_"))
        && ends_with_ascii_ci(&segment, ".db")
}

fn matches_pattern(pattern: FilePattern, path: &str) -> bool {
    match pattern {
        FilePattern::Temp => matches_temp_pattern(path),
        FilePattern::RotatedLog => matches_rotated_log_pattern(path),
        FilePattern::ThumbnailCache => matches_thumbnail_pattern(path),
        FilePattern::Any => true,
    }
}

fn file_rule(
    category: CleanupCategory,
    allow_root: Option<String>,
    pattern: FilePattern,
    min_age_hours: Option<u64>,
) -> Vec<CleanupRule> {
    allow_root
        .map(|allow_root| {
            CleanupRule::File(CleanupFileRule {
                category,
                allow_root,
                pattern: Some(pattern),
                min_age_hours,
                browser: None,
                profile: None,
                cache_kind: None,
            })
        })
        .into_iter()
        .collect()
}

fn temp_rules(category: CleanupCategory, roots: &[String]) -> Vec<CleanupRule> {
    roots
        .iter()
        .flat_map(|root| {
            file_rule(
                category,
                Some(root.clone()),
                FilePattern::Temp,
                Some(TEMP_MIN_AGE_HOURS),
            )
        })
        .collect()
}

/**
 * Static rule registry from the env snapshot; browser-cache rules are added only
 * by discovery (`resolve_cleanup_rules`).
 */
pub fn cleaner_rules(env: &Env, active_log: Option<&Path>) -> Vec<CleanupRule> {
    let local = local_app_data_dir(env);
    let mut rules = temp_rules(CleanupCategory::UserTemp, &user_temp_roots(env));
    rules.extend(temp_rules(
        CleanupCategory::WindowsTemp,
        &windows_temp_root(env).into_iter().collect::<Vec<_>>(),
    ));
    rules.push(CleanupRule::RecycleVolume);
    rules.extend(file_rule(
        CleanupCategory::ThumbnailCache,
        local.map(|local| format!("{local}\\Microsoft\\Windows\\Explorer")),
        FilePattern::ThumbnailCache,
        None,
    ));
    rules.extend(file_rule(
        CleanupCategory::LogFiles,
        active_log.and_then(path_parent_string),
        FilePattern::RotatedLog,
        Some(LOG_MIN_AGE_HOURS),
    ));
    rules
}

pub fn matches_cleanup_rule(path: &str, rule: &CleanupRule) -> bool {
    match rule {
        CleanupRule::RecycleVolume => is_recycle_volume_path(path),
        CleanupRule::File(rule) => {
            if !is_path_strictly_under_root(path, &rule.allow_root) {
                return false;
            }
            rule.pattern
                .is_none_or(|pattern| matches_pattern(pattern, path))
        }
    }
}

pub fn find_cleanup_rule<'a>(path: &str, rules: &'a [CleanupRule]) -> Option<&'a CleanupRule> {
    rules.iter().find(|rule| matches_cleanup_rule(path, rule))
}

pub fn find_file_rule<'a>(path: &str, rules: &'a [CleanupRule]) -> Option<&'a CleanupFileRule> {
    match find_cleanup_rule(path, rules) {
        Some(CleanupRule::File(rule)) => Some(rule),
        _ => None,
    }
}

pub fn file_rule_for(category: CleanupCategory, rules: &[CleanupRule]) -> Option<&CleanupFileRule> {
    rules.iter().find_map(|rule| match rule {
        CleanupRule::File(file) if file.category == category => Some(file),
        _ => None,
    })
}

/** Allow roots for file categories, deduped and free of nested roots. */
pub fn roots_for_category(category: CleanupCategory, rules: &[CleanupRule]) -> Vec<String> {
    let roots: Vec<String> = rules
        .iter()
        .filter_map(|rule| match rule {
            CleanupRule::File(file) if file.category == category => Some(file.allow_root.clone()),
            _ => None,
        })
        .collect();
    dedupe_roots(&roots)
}

pub fn min_age_hours_for(category: CleanupCategory, rules: &[CleanupRule]) -> Option<u64> {
    file_rule_for(category, rules).and_then(|rule| rule.min_age_hours)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::system_roots::Env;
    use std::collections::HashMap;

    fn env() -> Env {
        HashMap::from([
            (
                "LOCALAPPDATA".to_owned(),
                "C:\\Users\\alice\\AppData\\Local".to_owned(),
            ),
            (
                "APPDATA".to_owned(),
                "C:\\Users\\alice\\AppData\\Roaming".to_owned(),
            ),
            (
                "TEMP".to_owned(),
                "C:\\Users\\alice\\AppData\\Local\\Temp".to_owned(),
            ),
            ("WINDIR".to_owned(), "C:\\Windows".to_owned()),
        ])
    }

    #[test]
    fn builds_static_rules_for_all_file_categories_and_recycle() {
        let log =
            Path::new("C:\\Users\\alice\\AppData\\Local\\com.systemdeck.app\\logs\\systemdeck.log");
        let rules = cleaner_rules(&env(), Some(log));
        assert!(rules.contains(&CleanupRule::RecycleVolume));
        assert_eq!(
            roots_for_category(CleanupCategory::UserTemp, &rules),
            vec!["C:\\Users\\alice\\AppData\\Local\\Temp".to_owned()]
        );
        assert_eq!(
            roots_for_category(CleanupCategory::WindowsTemp, &rules),
            vec!["C:\\Windows\\Temp".to_owned()]
        );
        assert_eq!(
            roots_for_category(CleanupCategory::ThumbnailCache, &rules),
            vec!["C:\\Users\\alice\\AppData\\Local\\Microsoft\\Windows\\Explorer".to_owned()]
        );
        assert_eq!(
            roots_for_category(CleanupCategory::LogFiles, &rules),
            vec!["C:\\Users\\alice\\AppData\\Local\\com.systemdeck.app\\logs".to_owned()]
        );
        assert_eq!(
            min_age_hours_for(CleanupCategory::UserTemp, &rules),
            Some(24)
        );
        assert_eq!(
            min_age_hours_for(CleanupCategory::LogFiles, &rules),
            Some(24)
        );
        assert_eq!(
            min_age_hours_for(CleanupCategory::ThumbnailCache, &rules),
            None
        );
    }

    #[test]
    fn matches_temp_thumbnail_log_and_recycle_patterns() {
        let temp = CleanupRule::File(CleanupFileRule {
            category: CleanupCategory::UserTemp,
            allow_root: "C:\\Temp".to_owned(),
            pattern: Some(FilePattern::Temp),
            min_age_hours: Some(24),
            browser: None,
            profile: None,
            cache_kind: None,
        });
        assert!(matches_cleanup_rule("c:/temp/old.TMP", &temp));
        assert!(matches_cleanup_rule("C:\\Temp\\x.bak", &temp));
        assert!(!matches_cleanup_rule("C:\\Temp\\x.txt", &temp));
        assert!(!matches_cleanup_rule("C:\\Temp2\\x.tmp", &temp));

        let thumb = CleanupRule::File(CleanupFileRule {
            category: CleanupCategory::ThumbnailCache,
            allow_root: "C:\\Explorer".to_owned(),
            pattern: Some(FilePattern::ThumbnailCache),
            min_age_hours: None,
            browser: None,
            profile: None,
            cache_kind: None,
        });
        assert!(matches_cleanup_rule(
            "C:\\Explorer\\thumbcache_256.db",
            &thumb
        ));
        assert!(!matches_cleanup_rule(
            "C:\\Explorer\\thumbcache_256.dbx",
            &thumb
        ));

        let logs = CleanupRule::File(CleanupFileRule {
            category: CleanupCategory::LogFiles,
            allow_root: "C:\\Logs".to_owned(),
            pattern: Some(FilePattern::RotatedLog),
            min_age_hours: Some(24),
            browser: None,
            profile: None,
            cache_kind: None,
        });
        assert!(matches_cleanup_rule("C:\\Logs\\systemdeck.log.3", &logs));
        assert!(!matches_cleanup_rule("C:\\Logs\\systemdeck.log", &logs));
        assert!(!matches_cleanup_rule("C:\\Logs\\systemdeck.log.x", &logs));

        assert!(is_recycle_volume_path("C:\\$Recycle.Bin"));
        assert!(!is_recycle_volume_path("C:\\$Recycle.Bin\\sub"));
        assert!(!is_recycle_volume_path("C:\\$Recycle.Bin2"));
    }
}
