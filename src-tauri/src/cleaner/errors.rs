use crate::ipc::result::{IpcError, codes};

/** Cleaner operations surface only controlled IpcError values (no stack/detail). */
pub type CleanerError = IpcError;

pub fn already_active() -> CleanerError {
    CleanerError::new(
        codes::CLEAN_ALREADY_ACTIVE,
        "Операция очистки уже выполняется",
    )
}

pub fn session_not_found() -> CleanerError {
    CleanerError::new(
        codes::CLEAN_SESSION_NOT_FOUND,
        "Предпросмотр недействителен или истёк",
    )
}

pub fn empty_selection() -> CleanerError {
    CleanerError::new(codes::CLEAN_EMPTY_SELECTION, "Не выбраны кандидаты")
}

pub fn unknown_candidate() -> CleanerError {
    CleanerError::new(
        codes::CLEAN_UNKNOWN_CANDIDATE,
        "Кандидат не принадлежит сессии предпросмотра",
    )
}

pub fn rejected_selection(code: &str) -> CleanerError {
    CleanerError::new(code, "Выбранный кандидат более не подлежит удалению")
}
