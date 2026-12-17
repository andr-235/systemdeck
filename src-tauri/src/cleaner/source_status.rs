use crate::cleaner::browser_roots::BrowserDiscovery;
use crate::cleaner::candidates::CleanupCandidateDraft;
use crate::cleaner::contracts::{CleanupCategory, CleanupPreviewSource, PreviewSourceStatus};
use crate::cleaner::rules::{CleanupRule, min_age_hours_for};
use crate::cleaner::walker::CollectResult;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceStatus {
    pub status: PreviewSourceStatus,
    pub reason: Option<String>,
}

fn access_reason(code: Option<i32>) -> String {
    match code {
        Some(5) | Some(32) | Some(33) => "Нет доступа: требуются права администратора".to_owned(),
        Some(2) | Some(3) | Some(267) => "Каталог не найден".to_owned(),
        _ => "Источник недоступен".to_owned(),
    }
}

/** Reason for an empty roots set: an env var gave no valid path. */
pub fn missing_roots_reason(category: CleanupCategory) -> String {
    match category {
        CleanupCategory::WindowsTemp => {
            "Системный каталог не определён: переменная %WINDIR% пуста или повреждена".to_owned()
        }
        CleanupCategory::UserTemp => {
            "Каталог TEMP не определён: переменная %LOCALAPPDATA% пуста или повреждена".to_owned()
        }
        CleanupCategory::LogFiles => {
            "Каталог логов SystemDeck не определён: Application Log не инициализирован".to_owned()
        }
        _ => "Источник не настроен".to_owned(),
    }
}

/** `unavailable` (no/read-denied roots) differs from `empty` (roots read, no candidates). */
pub fn resolve_source_status(
    category: CleanupCategory,
    total_roots: usize,
    collected: &CollectResult,
    candidate_count: usize,
) -> SourceStatus {
    if total_roots == 0 {
        return SourceStatus {
            status: PreviewSourceStatus::Unavailable,
            reason: Some(missing_roots_reason(category)),
        };
    }
    if let Some(first) = collected.unavailable_roots.first() {
        let status = if collected.unavailable_roots.len() == total_roots {
            PreviewSourceStatus::Unavailable
        } else {
            PreviewSourceStatus::Partial
        };
        return SourceStatus {
            status,
            reason: Some(access_reason(first.code)),
        };
    }
    if !collected.inaccessible_dirs.is_empty() {
        return SourceStatus {
            status: PreviewSourceStatus::Partial,
            reason: Some("Часть каталогов недоступна для чтения".to_owned()),
        };
    }
    SourceStatus {
        status: if candidate_count == 0 {
            PreviewSourceStatus::Empty
        } else {
            PreviewSourceStatus::Ok
        },
        reason: None,
    }
}

pub struct BrowserSourceInput<'a> {
    pub roots: &'a [String],
    pub collected: &'a CollectResult,
    pub candidate_count: usize,
    pub discovery: &'a BrowserDiscovery,
}

/** browser-cache distinguishes absent browser/profile (`empty`) from denied access. */
pub fn browser_source_status(input: &BrowserSourceInput<'_>) -> SourceStatus {
    let unreadable = &input.collected.unavailable_roots;
    let denied = &input.discovery.denied;
    if input.roots.is_empty() {
        if let Some(first) = denied.first() {
            return SourceStatus {
                status: PreviewSourceStatus::Unavailable,
                reason: Some(access_reason(first.code)),
            };
        }
        if input.discovery.env_missing {
            return SourceStatus {
                status: PreviewSourceStatus::Unavailable,
                reason: Some(
                    "Каталоги данных браузеров не определены: переменные окружения пусты или повреждены"
                        .to_owned(),
                ),
            };
        }
        return SourceStatus {
            status: PreviewSourceStatus::Empty,
            reason: None,
        };
    }
    if !unreadable.is_empty() || !denied.is_empty() {
        let first_code = if let Some(first) = unreadable.first() {
            first.code
        } else {
            denied.first().and_then(|root| root.code)
        };
        let status = if input.roots.len() == unreadable.len() {
            PreviewSourceStatus::Unavailable
        } else {
            PreviewSourceStatus::Partial
        };
        return SourceStatus {
            status,
            reason: Some(access_reason(first_code)),
        };
    }
    if !input.collected.inaccessible_dirs.is_empty() {
        return SourceStatus {
            status: PreviewSourceStatus::Partial,
            reason: Some("Часть каталогов недоступна для чтения".to_owned()),
        };
    }
    SourceStatus {
        status: if input.candidate_count == 0 {
            PreviewSourceStatus::Empty
        } else {
            PreviewSourceStatus::Ok
        },
        reason: None,
    }
}

pub struct PreviewSourceInput<'a> {
    pub category: CleanupCategory,
    pub rules: &'a [CleanupRule],
    pub roots: &'a [String],
    pub collected: &'a CollectResult,
    pub candidates: &'a [CleanupCandidateDraft],
    pub status: Option<SourceStatus>,
}

/** Source preview row: status/reason, counters, estimated bytes and rule age threshold. */
pub fn build_preview_source(input: PreviewSourceInput<'_>) -> CleanupPreviewSource {
    let estimated_bytes: u64 = input
        .candidates
        .iter()
        .map(|candidate| candidate.size_bytes)
        .sum();
    let resolved = input.status.unwrap_or_else(|| {
        resolve_source_status(
            input.category,
            input.roots.len(),
            input.collected,
            input.candidates.len(),
        )
    });
    CleanupPreviewSource {
        category: input.category,
        status: resolved.status,
        reason: resolved.reason,
        min_age_hours: min_age_hours_for(input.category, input.rules),
        candidate_count: input.candidates.len() as u64,
        estimated_bytes,
        inaccessible_directories: input.collected.inaccessible_dirs.len() as u64,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::browser_roots::{BrowserDeniedRoot, BrowserDiscovery};
    use crate::cleaner::walker::{CollectResult, UnavailableRoot};

    #[test]
    fn maps_win32_codes_to_reasons_and_statuses() {
        for (code, reason) in [
            (Some(5), "Нет доступа: требуются права администратора"),
            (Some(32), "Нет доступа: требуются права администратора"),
            (Some(33), "Нет доступа: требуются права администратора"),
            (Some(2), "Каталог не найден"),
            (Some(3), "Каталог не найден"),
            (Some(267), "Каталог не найден"),
            (None, "Источник недоступен"),
        ] {
            let collected = CollectResult {
                unavailable_roots: vec![UnavailableRoot {
                    root: "C:\\Temp".to_owned(),
                    code,
                }],
                ..CollectResult::default()
            };
            let result = resolve_source_status(CleanupCategory::UserTemp, 1, &collected, 0);
            assert_eq!(result.status, PreviewSourceStatus::Unavailable);
            assert_eq!(result.reason.as_deref(), Some(reason));
        }

        let partial = CollectResult {
            unavailable_roots: vec![UnavailableRoot {
                root: "C:\\A".to_owned(),
                code: Some(2),
            }],
            ..CollectResult::default()
        };
        let status = resolve_source_status(CleanupCategory::UserTemp, 2, &partial, 0);
        assert_eq!(status.status, PreviewSourceStatus::Partial);
        assert_eq!(
            resolve_source_status(CleanupCategory::UserTemp, 0, &CollectResult::default(), 0)
                .status,
            PreviewSourceStatus::Unavailable
        );
        assert_eq!(
            resolve_source_status(CleanupCategory::UserTemp, 1, &CollectResult::default(), 0)
                .status,
            PreviewSourceStatus::Empty
        );
        assert_eq!(
            resolve_source_status(CleanupCategory::UserTemp, 1, &CollectResult::default(), 2)
                .status,
            PreviewSourceStatus::Ok
        );
    }

    #[test]
    fn browser_status_distinguishes_absent_browser_from_denied_access() {
        let roots: Vec<String> = Vec::new();
        let collected = CollectResult::default();
        let empty_discovery = BrowserDiscovery::default();
        let input = BrowserSourceInput {
            roots: &roots,
            collected: &collected,
            candidate_count: 0,
            discovery: &empty_discovery,
        };
        assert_eq!(
            browser_source_status(&input).status,
            PreviewSourceStatus::Empty
        );

        let denied = BrowserDiscovery {
            denied: vec![BrowserDeniedRoot {
                root: "C:\\Local\\Google\\Chrome\\User Data".to_owned(),
                code: Some(5),
            }],
            ..BrowserDiscovery::default()
        };
        let input = BrowserSourceInput {
            roots: &roots,
            collected: &collected,
            candidate_count: 0,
            discovery: &denied,
        };
        let status = browser_source_status(&input);
        assert_eq!(status.status, PreviewSourceStatus::Unavailable);
        assert_eq!(
            status.reason.as_deref(),
            Some("Нет доступа: требуются права администратора")
        );

        let env_missing = BrowserDiscovery {
            env_missing: true,
            ..BrowserDiscovery::default()
        };
        let input = BrowserSourceInput {
            roots: &roots,
            collected: &collected,
            candidate_count: 0,
            discovery: &env_missing,
        };
        assert_eq!(
            browser_source_status(&input).status,
            PreviewSourceStatus::Unavailable
        );
    }
}
