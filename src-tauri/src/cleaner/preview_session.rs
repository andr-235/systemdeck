use std::sync::Arc;

use crate::cleaner::candidates::CleanupCandidateDraft;
use crate::cleaner::clock::{CleanerClock, CleanerIdGenerator};
use crate::cleaner::contracts::{
    CleanerPreviewResponse, CleanupPreviewCandidate, CleanupPreviewSource,
};
use crate::cleaner::errors::{self, CleanerError};

/** Preview session validity: deletion is impossible after expiry. */
pub const CLEANUP_SESSION_TTL_MS: u64 = 5 * 60_000;

#[derive(Debug, Clone, PartialEq)]
pub struct PreviewSession {
    pub id: String,
    pub expires_at: u64,
    pub candidates: Vec<CleanupPreviewCandidate>,
}

impl PreviewSession {
    pub fn resolve(&self, candidate_id: &str) -> Option<CleanupPreviewCandidate> {
        self.candidates
            .iter()
            .find(|candidate| candidate.id == candidate_id)
            .cloned()
    }
}

/** Single active preview session; a new one invalidates the previous (ADR 0017). */
pub struct PreviewSessionStore {
    ttl_ms: u64,
    clock: Arc<dyn CleanerClock>,
    id_generator: Arc<dyn CleanerIdGenerator>,
    current: Option<PreviewSession>,
}

impl PreviewSessionStore {
    pub fn new(
        clock: Arc<dyn CleanerClock>,
        id_generator: Arc<dyn CleanerIdGenerator>,
        ttl_ms: u64,
    ) -> Self {
        Self {
            ttl_ms,
            clock,
            id_generator,
            current: None,
        }
    }

    pub fn create(
        &mut self,
        drafts: Vec<CleanupCandidateDraft>,
        sources: Vec<CleanupPreviewSource>,
    ) -> CleanerPreviewResponse {
        let session_id = self.id_generator.next_id();
        let created_at = self.clock.epoch_ms();
        let mut candidates = Vec::with_capacity(drafts.len());
        let mut estimated_bytes = 0;
        for draft in drafts {
            let candidate = CleanupPreviewCandidate {
                id: format!("{session_id}:{}", self.id_generator.next_id()),
                path: draft.path,
                size_bytes: draft.size_bytes,
                category: draft.category,
                mtime_ms: draft.mtime_ms,
                browser: draft.browser,
                profile: draft.browser.and(draft.profile),
                cache_kind: draft.browser.and(draft.cache_kind),
            };
            estimated_bytes += candidate.size_bytes;
            candidates.push(candidate);
        }
        let expires_at = created_at + self.ttl_ms;
        let response = CleanerPreviewResponse {
            session_id: session_id.clone(),
            candidates: candidates.clone(),
            estimated_bytes,
            sources,
            expires_at,
        };
        self.current = Some(PreviewSession {
            id: session_id,
            expires_at,
            candidates,
        });
        response
    }

    fn get_active(&mut self, session_id: &str) -> Option<&PreviewSession> {
        let expired = {
            let session = self.current.as_ref()?;
            if session.id != session_id {
                return None;
            }
            self.clock.epoch_ms() >= session.expires_at
        };
        if expired {
            self.current = None;
            return None;
        }
        self.current.as_ref()
    }

    /** Resolve candidate IDs within the active session; duplicate IDs are ignored. */
    pub fn resolve_selected(
        &mut self,
        session_id: &str,
        candidate_ids: &[String],
    ) -> Result<Vec<CleanupPreviewCandidate>, CleanerError> {
        if self.get_active(session_id).is_none() {
            return Err(errors::session_not_found());
        }
        if candidate_ids.is_empty() {
            return Err(errors::empty_selection());
        }
        let session = self
            .get_active(session_id)
            .ok_or_else(errors::session_not_found)?
            .clone();
        let mut seen = std::collections::HashSet::new();
        let mut selected = Vec::new();
        for id in candidate_ids {
            if !seen.insert(id.as_str()) {
                continue;
            }
            let candidate = session.resolve(id).ok_or_else(errors::unknown_candidate)?;
            selected.push(candidate);
        }
        Ok(selected)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cleaner::contracts::CleanupCategory;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FixedClock(AtomicU64);

    impl FixedClock {
        fn new(value: u64) -> Self {
            Self(AtomicU64::new(value))
        }
    }

    impl CleanerClock for FixedClock {
        fn epoch_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }

        fn monotonic_ms(&self) -> u64 {
            self.0.load(Ordering::SeqCst)
        }
    }

    struct SequenceIds(AtomicU64);

    impl CleanerIdGenerator for SequenceIds {
        fn next_id(&self) -> String {
            format!("id{}", self.0.fetch_add(1, Ordering::SeqCst))
        }
    }

    fn store(clock: Arc<FixedClock>) -> PreviewSessionStore {
        PreviewSessionStore::new(clock, Arc::new(SequenceIds(AtomicU64::new(0))), 300_000)
    }

    fn draft(path: &str, size: u64) -> CleanupCandidateDraft {
        CleanupCandidateDraft {
            path: path.to_owned(),
            size_bytes: size,
            category: CleanupCategory::UserTemp,
            mtime_ms: Some(1.0),
            browser: None,
            profile: None,
            cache_kind: None,
        }
    }

    #[test]
    fn creates_session_with_unique_ids_and_ttl_then_expires() {
        let clock = Arc::new(FixedClock::new(1_000));
        let mut store = store(Arc::clone(&clock));
        let response = store.create(
            vec![draft("C:\\Temp\\a.tmp", 10), draft("C:\\Temp\\b.tmp", 5)],
            Vec::new(),
        );
        assert_eq!(response.session_id, "id0");
        assert_eq!(response.expires_at, 301_000);
        assert_eq!(response.estimated_bytes, 15);
        assert_eq!(response.candidates[0].id, "id0:id1");
        assert_eq!(response.candidates[1].id, "id0:id2");

        let ids = vec!["id0:id1".to_owned(), "id0:id1".to_owned()];
        assert_eq!(store.resolve_selected("id0", &ids).unwrap().len(), 1);
        assert_eq!(
            store
                .resolve_selected("id0", &["unknown".to_owned()])
                .unwrap_err(),
            errors::unknown_candidate()
        );
        assert_eq!(
            store.resolve_selected("id0", &[]).unwrap_err(),
            errors::empty_selection()
        );

        clock.0.store(301_000, Ordering::SeqCst);
        assert_eq!(
            store
                .resolve_selected("id0", &["id0:id1".to_owned()])
                .unwrap_err(),
            errors::session_not_found()
        );
    }

    #[test]
    fn new_session_invalidates_previous_and_unknown_session_is_rejected() {
        let clock = Arc::new(FixedClock::new(1_000));
        let mut store = store(clock);
        store.create(vec![draft("C:\\Temp\\a.tmp", 10)], Vec::new());
        let second = store.create(vec![draft("C:\\Temp\\b.tmp", 5)], Vec::new());
        assert_eq!(second.session_id, "id2");
        assert_eq!(
            store
                .resolve_selected("id0", &["id0:id1".to_owned()])
                .unwrap_err(),
            errors::session_not_found()
        );
        assert_eq!(
            store
                .resolve_selected("id2", &["id2:id3".to_owned()])
                .unwrap()
                .len(),
            1
        );
    }
}
