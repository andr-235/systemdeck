use std::path::Path;

use crate::cleaner::contracts::{CleanupBrowser, CleanupCacheKind, CleanupCategory};
use crate::cleaner::protected_paths::is_protected_path;
use crate::cleaner::rules::{CleanupFileRule, CleanupRule, find_cleanup_rule, find_file_rule};
use crate::cleaner::system_roots::Env;
use crate::cleaner::walker::RawCleanupEntry;
use crate::ipc::result::codes;

const HOUR_MS: f64 = 3_600_000.0;

/** Draft candidate before the preview session assigns candidate IDs. */
#[derive(Debug, Clone, PartialEq)]
pub struct CleanupCandidateDraft {
    pub path: String,
    pub size_bytes: u64,
    pub category: CleanupCategory,
    pub mtime_ms: Option<f64>,
    pub browser: Option<CleanupBrowser>,
    pub profile: Option<String>,
    pub cache_kind: Option<CleanupCacheKind>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CandidateBuildResult {
    pub candidates: Vec<CleanupCandidateDraft>,
    pub skipped_outside_rules: u64,
    pub skipped_protected: u64,
    pub skipped_symlink: u64,
    pub skipped_too_young: u64,
    pub inaccessible: u64,
}

fn is_old_enough(entry: &RawCleanupEntry, rule: &CleanupFileRule, now_ms: u64) -> bool {
    let Some(min_age_hours) = rule.min_age_hours else {
        return true;
    };
    let Some(mtime_ms) = entry.mtime_ms else {
        return false;
    };
    now_ms as f64 - mtime_ms >= min_age_hours as f64 * HOUR_MS
}

/** Only entries covered by allow rules, old enough and not protected become candidates. */
pub fn build_cleanup_candidates(
    entries: &[RawCleanupEntry],
    now_ms: u64,
    rules: &[CleanupRule],
    env: &Env,
    active_log: Option<&Path>,
) -> CandidateBuildResult {
    let mut result = CandidateBuildResult {
        candidates: Vec::new(),
        skipped_outside_rules: 0,
        skipped_protected: 0,
        skipped_symlink: 0,
        skipped_too_young: 0,
        inaccessible: 0,
    };
    for entry in entries {
        if entry.is_symlink {
            result.skipped_symlink += 1;
            continue;
        }
        if entry.inaccessible {
            result.inaccessible += 1;
        }
        if is_protected_path(&entry.path, env, active_log) {
            result.skipped_protected += 1;
            continue;
        }
        let Some(rule) = find_file_rule(&entry.path, rules) else {
            result.skipped_outside_rules += 1;
            continue;
        };
        if !is_old_enough(entry, rule, now_ms) {
            result.skipped_too_young += 1;
            continue;
        }
        result.candidates.push(CleanupCandidateDraft {
            path: entry.path.clone(),
            size_bytes: if entry.inaccessible {
                0
            } else {
                entry.size_bytes
            },
            category: rule.category,
            mtime_ms: entry.mtime_ms,
            browser: rule.browser,
            profile: rule.profile.clone(),
            cache_kind: rule.cache_kind,
        });
    }
    result
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeletionVerdict {
    Allowed,
    Denied { code: String },
}

/** Deletion guard: protected paths and paths outside rules are blocked before deletion. */
pub fn is_deletion_allowed(
    path: &str,
    rules: &[CleanupRule],
    env: &Env,
    active_log: Option<&Path>,
) -> DeletionVerdict {
    if is_protected_path(path, env, active_log) {
        return DeletionVerdict::Denied {
            code: codes::CLEAN_PROTECTED_PATH.to_owned(),
        };
    }
    if find_cleanup_rule(path, rules).is_none() {
        return DeletionVerdict::Denied {
            code: codes::CLEAN_OUTSIDE_RULES.to_owned(),
        };
    }
    DeletionVerdict::Allowed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::paths::is_path_strictly_under_root;
    use crate::cleaner::rules::{FilePattern, TEMP_MIN_AGE_HOURS};
    use crate::cleaner::walker::RawCleanupEntry;
    use std::collections::HashMap;

    fn env() -> Env {
        HashMap::from([("WINDIR".to_owned(), "C:\\Windows".to_owned())])
    }

    fn temp_rule() -> CleanupRule {
        CleanupRule::File(CleanupFileRule {
            category: CleanupCategory::UserTemp,
            allow_root: "C:\\Temp".to_owned(),
            pattern: Some(FilePattern::Temp),
            min_age_hours: Some(TEMP_MIN_AGE_HOURS),
            browser: None,
            profile: None,
            cache_kind: None,
        })
    }

    fn entry(path: &str, mtime_ms: f64) -> RawCleanupEntry {
        RawCleanupEntry {
            path: path.to_owned(),
            size_bytes: 10,
            mtime_ms: Some(mtime_ms),
            is_symlink: false,
            inaccessible: false,
        }
    }

    #[test]
    fn filters_by_protection_rules_age_and_keeps_mtime() {
        let rules = vec![temp_rule(), CleanupRule::RecycleVolume];
        let now = 2_000_000_000.0 as u64;
        let old = now as f64 - 25.0 * 3_600_000.0;
        let young = now as f64 - 23.0 * 3_600_000.0;
        let entries = vec![
            entry("C:\\Temp\\old.tmp", old),
            entry("C:\\Temp\\young.tmp", young),
            RawCleanupEntry {
                mtime_ms: None,
                ..entry("C:\\Temp\\no-mtime.tmp", old)
            },
            entry("C:\\Windows\\System32\\old.tmp", old),
            entry("C:\\Other\\old.tmp", old),
            RawCleanupEntry {
                is_symlink: true,
                ..entry("C:\\Temp\\link.tmp", old)
            },
        ];
        let built = build_cleanup_candidates(&entries, now, &rules, &env(), None);
        assert_eq!(built.candidates.len(), 1);
        assert_eq!(built.candidates[0].path, "C:\\Temp\\old.tmp");
        assert_eq!(built.candidates[0].mtime_ms, Some(old));
        assert_eq!(built.skipped_too_young, 2);
        assert_eq!(built.skipped_outside_rules, 1);
        assert_eq!(built.skipped_protected, 1);
        assert_eq!(built.skipped_symlink, 1);
    }

    #[test]
    fn guard_rejects_protected_outside_rules_and_allows_recycle_only_exact_root() {
        let rules = vec![temp_rule(), CleanupRule::RecycleVolume];
        assert_eq!(
            is_deletion_allowed("C:\\Temp\\old.tmp", &rules, &env(), None),
            DeletionVerdict::Allowed
        );
        assert_eq!(
            is_deletion_allowed("C:\\Windows\\System32\\x", &rules, &env(), None),
            DeletionVerdict::Denied {
                code: "CLEAN_PROTECTED_PATH".to_owned()
            }
        );
        assert_eq!(
            is_deletion_allowed("C:\\Other\\x.tmp", &rules, &env(), None),
            DeletionVerdict::Denied {
                code: "CLEAN_OUTSIDE_RULES".to_owned()
            }
        );
        assert_eq!(
            is_deletion_allowed("C:\\$Recycle.Bin", &rules, &env(), None),
            DeletionVerdict::Allowed
        );
        assert_eq!(
            is_deletion_allowed("C:\\$Recycle.Bin\\x", &rules, &env(), None),
            DeletionVerdict::Denied {
                code: "CLEAN_OUTSIDE_RULES".to_owned()
            }
        );
        assert!(is_path_strictly_under_root("C:\\Temp\\a.tmp", "C:\\Temp"));
    }
}
