use std::path::Path;

use crate::cleaner::browser_roots::{
    BrowserDiscovery, browser_cache_rules, discover_browser_cache_roots,
};
use crate::cleaner::candidates::{CleanupCandidateDraft, build_cleanup_candidates};
use crate::cleaner::contracts::{CleanupCategory, CleanupPreviewSource};
use crate::cleaner::recycle_bin::{RecycleShell, build_recycle_preview};
use crate::cleaner::rules::{CleanupRule, cleaner_rules, roots_for_category};
use crate::cleaner::source_status::{
    BrowserSourceInput, PreviewSourceInput, SourceStatus, browser_source_status,
    build_preview_source,
};
use crate::cleaner::system_roots::Env;
use crate::cleaner::walker::{CleanerFs, collect_cleanup_candidates};
use crate::util::logger::Logger;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedCleanupRules {
    pub rules: Vec<CleanupRule>,
    pub browser: BrowserDiscovery,
}

/** Fresh rules for a step: both preview and delete re-discover browser cache dirs. */
pub fn resolve_cleanup_rules(
    fs: &dyn CleanerFs,
    env: &Env,
    active_log: Option<&Path>,
) -> ResolvedCleanupRules {
    let browser = discover_browser_cache_roots(env, fs);
    let mut rules = cleaner_rules(env, active_log);
    rules.extend(browser_cache_rules(&browser));
    ResolvedCleanupRules { rules, browser }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CleanupPreview {
    pub candidates: Vec<CleanupCandidateDraft>,
    pub sources: Vec<CleanupPreviewSource>,
}

pub struct PreviewOptions<'a> {
    pub now_ms: u64,
    pub env: &'a Env,
    pub active_log: Option<&'a Path>,
    pub recycle_shell: &'a dyn RecycleShell,
    pub logger: &'a Logger,
}

fn recycle_draft(
    candidate: crate::cleaner::recycle_bin::RecycleCandidate,
) -> CleanupCandidateDraft {
    CleanupCandidateDraft {
        path: candidate.path,
        size_bytes: candidate.size_bytes,
        category: candidate.category,
        mtime_ms: None,
        browser: None,
        profile: None,
        cache_kind: None,
    }
}

struct CollectContext<'a> {
    fs: &'a dyn CleanerFs,
    options: &'a PreviewOptions<'a>,
    rules: &'a [CleanupRule],
    browser: &'a BrowserDiscovery,
}

fn collect_category(
    category: CleanupCategory,
    context: &CollectContext<'_>,
) -> (Vec<CleanupCandidateDraft>, CleanupPreviewSource) {
    if category == CleanupCategory::RecycleBin {
        let preview = build_recycle_preview(
            context.options.recycle_shell,
            context.rules,
            context.options.logger,
        );
        return (
            preview.candidates.into_iter().map(recycle_draft).collect(),
            preview.source,
        );
    }
    let roots = roots_for_category(category, context.rules);
    let collected = collect_cleanup_candidates(&roots, context.fs);
    let built = build_cleanup_candidates(
        &collected.entries,
        context.options.now_ms,
        context.rules,
        context.options.env,
        context.options.active_log,
    );
    let candidates: Vec<CleanupCandidateDraft> = built
        .candidates
        .into_iter()
        .filter(|candidate| candidate.category == category)
        .collect();
    let status = if category == CleanupCategory::BrowserCache {
        Some(browser_source_status(&BrowserSourceInput {
            roots: &roots,
            collected: &collected,
            candidate_count: candidates.len(),
            discovery: context.browser,
        }))
    } else {
        None
    };
    let source = build_preview_source(PreviewSourceInput {
        category,
        rules: context.rules,
        roots: &roots,
        collected: &collected,
        candidates: &candidates,
        status: status.map(|value| SourceStatus {
            status: value.status,
            reason: value.reason,
        }),
    });
    (candidates, source)
}

/** Walk allow roots of each category; recycle-bin is measured only through Shell. */
pub fn build_cleanup_preview(
    categories: &[CleanupCategory],
    fs: &dyn CleanerFs,
    options: &PreviewOptions<'_>,
) -> CleanupPreview {
    let resolved = resolve_cleanup_rules(fs, options.env, options.active_log);
    let context = CollectContext {
        fs,
        options,
        rules: &resolved.rules,
        browser: &resolved.browser,
    };
    let mut candidates = Vec::new();
    let mut sources = Vec::new();
    for category in categories {
        let (mut part_candidates, source) = collect_category(*category, &context);
        candidates.append(&mut part_candidates);
        sources.push(source);
    }
    CleanupPreview {
        candidates,
        sources,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::contracts::PreviewSourceStatus;
    use crate::cleaner::recycle_bin::RecycleVolumeState;
    use crate::cleaner::test_support::{FakeCleanerFs as FakeFs, dir, file, stat};
    use crate::util::test_support;
    use std::collections::HashMap;

    struct FakeShell(RecycleVolumeState);

    impl RecycleShell for FakeShell {
        fn list_volumes(&self) -> Result<Vec<String>, String> {
            Ok(vec!["C:\\".to_owned()])
        }

        fn query(&self, _volume_root: &str) -> RecycleVolumeState {
            self.0.clone()
        }

        fn clear(&self, _volume_root: &str) -> Result<(), String> {
            Ok(())
        }
    }

    fn local_env(local: &str) -> HashMap<String, String> {
        HashMap::from([
            ("LOCALAPPDATA".to_owned(), local.to_owned()),
            ("WINDIR".to_owned(), "C:\\Windows".to_owned()),
        ])
    }

    fn empty_shell() -> FakeShell {
        FakeShell(RecycleVolumeState::Ok {
            size_bytes: 0,
            item_count: 0,
        })
    }

    #[test]
    fn builds_candidates_sources_and_recycle_aggregate() {
        let (logger, log_path) = test_support::temp_logger("cleaner-preview-test");
        let local = "C:\\Users\\alice\\AppData\\Local";
        let temp = format!("{local}\\Temp");
        let log_file = "C:\\Users\\alice\\AppData\\Local\\com.systemdeck.app\\logs\\systemdeck.log";
        let fs = FakeFs {
            dirs: HashMap::from([(
                temp.clone(),
                Ok(vec![file("old.tmp"), file("young.tmp"), file("keep.txt")]),
            )]),
            stats: HashMap::from([
                (format!("{temp}\\old.tmp"), Ok(stat(10, 1_000.0))),
                (format!("{temp}\\young.tmp"), Ok(stat(5, 1_999_999_000.0))),
                (format!("{temp}\\keep.txt"), Ok(stat(1, 1_000.0))),
            ]),
        };
        let env = local_env(local);
        let shell = FakeShell(RecycleVolumeState::Ok {
            size_bytes: 100,
            item_count: 2,
        });
        let options = PreviewOptions {
            now_ms: 2_000_000_000,
            env: &env,
            active_log: Some(Path::new(log_file)),
            recycle_shell: &shell,
            logger: &logger,
        };
        let preview = build_cleanup_preview(
            &[CleanupCategory::UserTemp, CleanupCategory::RecycleBin],
            &fs,
            &options,
        );
        assert_eq!(preview.sources.len(), 2);
        assert_eq!(preview.sources[0].status, PreviewSourceStatus::Ok);
        assert_eq!(preview.sources[0].candidate_count, 1);
        assert_eq!(preview.sources[0].min_age_hours, Some(24));
        assert_eq!(preview.sources[1].category, CleanupCategory::RecycleBin);
        assert_eq!(preview.sources[1].estimated_bytes, 100);
        assert_eq!(preview.candidates.len(), 2);
        assert_eq!(preview.candidates[0].path, format!("{temp}\\old.tmp"));
        assert_eq!(preview.candidates[1].path, "C:\\$Recycle.Bin");
        let _ = std::fs::remove_dir_all(log_path.parent().unwrap());
    }

    #[test]
    fn previews_tauri_log_rotations_and_excludes_active_and_young_logs() {
        let (logger, log_path) = test_support::temp_logger("cleaner-preview-logs");
        let local = "C:\\Users\\alice\\AppData\\Local";
        let log_dir = format!("{local}\\com.systemdeck.app\\logs");
        let active_log = format!("{log_dir}\\systemdeck.log");
        let rotated_old = format!("{log_dir}\\systemdeck.log.1");
        let rotated_young = format!("{log_dir}\\systemdeck.log.2");
        let other = format!("{log_dir}\\other.txt");
        let now = 2_000_000_000u64;
        let fs = FakeFs {
            dirs: HashMap::from([(
                log_dir.clone(),
                Ok(vec![
                    file("systemdeck.log"),
                    file("systemdeck.log.1"),
                    file("systemdeck.log.2"),
                    file("other.txt"),
                ]),
            )]),
            stats: HashMap::from([
                (active_log.clone(), Ok(stat(5, 1_000.0))),
                (rotated_old.clone(), Ok(stat(7, 1_000.0))),
                (rotated_young.clone(), Ok(stat(9, now as f64 - 60_000.0))),
                (other.clone(), Ok(stat(3, 1_000.0))),
            ]),
        };
        let env = local_env(local);
        let shell = empty_shell();
        let options = PreviewOptions {
            now_ms: now,
            env: &env,
            active_log: Some(Path::new(&active_log)),
            recycle_shell: &shell,
            logger: &logger,
        };
        let preview = build_cleanup_preview(&[CleanupCategory::LogFiles], &fs, &options);
        assert_eq!(preview.candidates.len(), 1);
        assert_eq!(preview.candidates[0].path, rotated_old);
        assert_eq!(preview.candidates[0].category, CleanupCategory::LogFiles);
        assert_eq!(preview.candidates[0].mtime_ms, Some(1_000.0));
        assert_eq!(preview.sources[0].category, CleanupCategory::LogFiles);
        assert_eq!(preview.sources[0].status, PreviewSourceStatus::Ok);
        assert_eq!(preview.sources[0].min_age_hours, Some(24));
        assert_eq!(preview.sources[0].candidate_count, 1);
        assert_eq!(preview.sources[0].estimated_bytes, 7);
        let _ = std::fs::remove_dir_all(log_path.parent().unwrap());
    }

    #[test]
    fn previews_browser_cache_candidates_with_profile_metadata() {
        let (logger, log_path) = test_support::temp_logger("cleaner-preview-browser");
        let local = "C:\\Users\\alice\\AppData\\Local";
        let roaming = "C:\\Users\\alice\\AppData\\Roaming";
        let chrome_base = format!("{local}\\Google\\Chrome\\User Data");
        let profile = format!("{chrome_base}\\Default");
        let cache = format!("{profile}\\Cache");
        let data = format!("{cache}\\data_0");
        let fs = FakeFs {
            dirs: HashMap::from([
                (chrome_base.clone(), Ok(vec![dir("Default")])),
                (profile.clone(), Ok(vec![file("Preferences"), dir("Cache")])),
                (cache.clone(), Ok(vec![file("data_0")])),
            ]),
            stats: HashMap::from([(data.clone(), Ok(stat(42, 1_000.0)))]),
        };
        let env = HashMap::from([
            ("LOCALAPPDATA".to_owned(), local.to_owned()),
            ("APPDATA".to_owned(), roaming.to_owned()),
            ("WINDIR".to_owned(), "C:\\Windows".to_owned()),
        ]);
        let shell = empty_shell();
        let options = PreviewOptions {
            now_ms: 2_000_000_000,
            env: &env,
            active_log: None,
            recycle_shell: &shell,
            logger: &logger,
        };
        let preview = build_cleanup_preview(&[CleanupCategory::BrowserCache], &fs, &options);
        assert_eq!(preview.candidates.len(), 1);
        let candidate = &preview.candidates[0];
        assert_eq!(candidate.path, data);
        assert_eq!(candidate.size_bytes, 42);
        assert_eq!(candidate.category, CleanupCategory::BrowserCache);
        assert_eq!(
            candidate.browser,
            Some(crate::cleaner::contracts::CleanupBrowser::Chrome)
        );
        assert_eq!(candidate.profile.as_deref(), Some("Default"));
        assert_eq!(
            candidate.cache_kind,
            Some(crate::cleaner::contracts::CleanupCacheKind::Cache)
        );
        assert_eq!(preview.sources[0].category, CleanupCategory::BrowserCache);
        assert_eq!(preview.sources[0].status, PreviewSourceStatus::Ok);
        assert_eq!(preview.sources[0].candidate_count, 1);
        assert_eq!(preview.sources[0].estimated_bytes, 42);
        assert_eq!(preview.sources[0].min_age_hours, None);
        let _ = std::fs::remove_dir_all(log_path.parent().unwrap());
    }
}
