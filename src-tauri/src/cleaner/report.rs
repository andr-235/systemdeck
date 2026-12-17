use crate::cleaner::contracts::{CleanupItemResult, CleanupReport};

/** Per-item report: partial failures/skips kept, summary matches item sums. */
pub fn build_cleanup_report(items: Vec<CleanupItemResult>) -> CleanupReport {
    let mut deleted = 0;
    let mut skipped = 0;
    let mut failed = 0;
    let mut freed_bytes = 0;
    for item in &items {
        match item {
            CleanupItemResult::Deleted { bytes_freed, .. } => {
                deleted += 1;
                freed_bytes += bytes_freed;
            }
            CleanupItemResult::Skipped { .. } => skipped += 1,
            CleanupItemResult::Failed { .. } => failed += 1,
        }
    }
    CleanupReport {
        total: items.len() as u64,
        items,
        deleted,
        skipped,
        failed,
        freed_bytes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::result::IpcError;

    #[test]
    fn report_counts_items_and_sums_freed_bytes() {
        let report = build_cleanup_report(vec![
            CleanupItemResult::Deleted {
                path: "C:\\Temp\\a.tmp".to_owned(),
                bytes_freed: 10,
            },
            CleanupItemResult::Skipped {
                path: "C:\\Temp\\b.tmp".to_owned(),
                bytes_freed: 0,
                code: "CLEAN_ENTRY_INVALID".to_owned(),
            },
            CleanupItemResult::Failed {
                path: "C:\\Temp\\c.tmp".to_owned(),
                bytes_freed: 0,
                error: IpcError::new("CLEAN_DELETE_FAILED", "Не удалось удалить элемент"),
            },
            CleanupItemResult::Deleted {
                path: "C:\\Temp\\d.tmp".to_owned(),
                bytes_freed: 5,
            },
        ]);
        assert_eq!(report.total, 4);
        assert_eq!(report.deleted, 2);
        assert_eq!(report.skipped, 1);
        assert_eq!(report.failed, 1);
        assert_eq!(report.freed_bytes, 15);
    }
}
