# Слои и границы Tauri + Rust: Main = Rust-ядро, Application API Adapter вместо Preload

Миграция SystemDeck с Electron на Tauri 2 + Rust (#72). Решили: три слоя — **Main** (Rust-ядро `src-tauri`), **Renderer** (React/TS) и **Shared** (TS-контракты); слой **Preload** убирается, вместо него **Application API Adapter** — единственный TS-модуль (`src/renderer/src/applicationApi.ts` или `src/renderer/src/api/`), импортирующий `@tauri-apps/api` и выставляющий `window.api: AppAPI`. Electron-каталог `src/preload` живёт только до удаления Electron.

## Решение

- **Форма Rust-проекта.** Один крейт `src-tauri` с модулями зеркально `src/main` (`ipc/`, `monitoring/`, `storage/`, `cleaner/`, `system/`, `security/`, `util/`); `main.rs` — только запуск, `lib.rs` — builder. Чистая логика не зависит от крейта `tauri` (trait-границы для ФС/Shell/времени, `cargo test` без GUI). Cargo workspace — только при доказанной необходимости.
- **Границы.** `@tauri-apps/*` допускается только в Application API Adapter; адаптер импортирует только `@shared/**` и `@tauri-apps/api`, не react-компоненты; остальной `src/renderer/**` — только `@shared/**`, react и свой код; `src/shared/**` — без `@tauri-apps/*`, `electron`, `node:*`; в Rust `ipc/` — единственное место `#[tauri::command]` и регистрации handler'ов, остальные модули без зависимости от `tauri`. Electron-правила сообщаются, пока Electron не удалён; `scripts/check-boundaries.mjs` переписывается в инфраструктурном срезе.
- **Стиль и гейты Rust.** `edition = "2024"`, `rust-toolchain.toml` с фиксацией `1.100.1`; `cargo fmt --check` (rustfmt, `max_width = 100`) и `cargo clippy --all-targets -- -D warnings` в `npm run check`. `check:file-size` 80 строк остаётся только для `.tsx`; для `.rs` жёсткого лимита нет (тесты `#[cfg(test)]` inline), правило «одна ответственность на файл» сохраняется.
- **Окно и security.** `tauri.conf.json` — 900×670, title `SystemDeck`, CSP, label главного окна; capabilities минимальные (`core:default`, без JS-плагинов `fs`/`shell`/`opener`/`log`); привилегированные операции — только через собственные `#[tauri::command]`; `on_navigation`, `on_permission_request`, `on_new_window`, `on_download` — в Rust-билдере окна; Application Log пишет Rust-ядро с сохранением Log Redaction.
- **Тесты.** Тесты Renderer/Shared на моках `window.api` не меняются; тесты `src/preload` заменяются тестами Application API Adapter; Vitest-тесты `src/main/ipc` переносятся в Rust unit-тесты.

## Considered Options

- **Оставить Preload как слой** — в Tauri нет отдельного привилегированного процесса-preload; мост `@tauri-apps/api` живёт в WebView, поэтому отдельный слой только размывал бы границы.
- **Несколько крейтов/workspace сразу** — оверхед до появления реальной необходимости; один крейт с модулями проще.
- **`@tauri-apps/api` напрямую в компонентах** — размазывает транспорт по UI и ломает замену `window.api` в тестах.

## Consequences

- Правила слоёв и `check:boundaries` применяются в инфраструктурном срезе; порядок срезов — #84.
- Electron-слой и его правила сохраняются до удаления Electron, новые фичи в Electron не ведутся.
- Как только Electron удалён, `src/preload`, Electron-правила `check:boundaries` и Electron-зависимости удаляются.
