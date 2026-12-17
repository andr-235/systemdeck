# SystemDeck

Настольное приложение для системного мониторинга Windows: Shell SystemDeck с Dashboard и страницами Monitoring, Processes, Storage и Cleaner; метрики и операции — в Rust-ядре, UI — на React, доступ к системе — через `window.api`.

Идёт миграция с Electron на Tauri 2 + Rust вертикальными срезами (карта #72). Electron-слой остаётся в репозитории как legacy до паритета и удаляется; слой заморожен: правки — только удаление или блокирующие баги по прямому указанию, рефакторинг и чистка дублей — в активных слоях.

## Стек

- Tauri 2.x + Rust (`src-tauri/`, `edition = "2024"`, `rust-toolchain.toml` фиксирует `1.100.1`)
- React 19 + TypeScript (renderer), сборка renderer — Vite (`vite.config.ts`)
- Упаковка — Tauri CLI (NSIS, `tauri.conf.json`)
- Проверки — ESLint, Prettier, `check:boundaries`, Vitest, `cargo fmt`/`clippy`/`test`

## Архитектура (Main / Renderer / Shared)

- **Main** (`src-tauri/`) — Rust-ядро: ОС, Tauri runtime, команды, мониторинг, Storage Scan, Cleaner и Application Log; единственный слой с Privileged API. Окно 900×670, заголовок `SystemDeck`, capabilities минимальные (`core:default`, без JS-плагинов), привилегированные операции — только собственные `#[tauri::command]` в `ipc/`, харденинг окна — в Rust-билдере (`on_navigation`, `on_permission_request`, `on_new_window`, `on_download`).
- **Renderer** (`src/renderer/src/`) — React UI без доступа к ОС и Tauri runtime. **Application API Adapter** (`src/renderer/src/applicationApi.ts`) — единственное место с `@tauri-apps/api`; выставляет `window.api: AppAPI` (тип из `src/shared/api.ts`). Слой Preload упразднён.
- **Shared** (`src/shared/`) — кросс-слойные контракты: типы, `const` литералы и чистые хелперы без runtime-зависимостей от Tauri/Electron/Node; алиас `@shared/*`. `IPC_CHANNELS` — snake_case-имена Tauri-команд, `IPC_PUSH_CHANNELS` — `systemdeck:push:*`; Rust-структуры зеркалят контракты вручную (ADR 0021).
- **Electron legacy** (`src/main/`, `src/preload/`, `electron.vite.config.ts`, `electron-builder.yml`, скрипты `*:electron`) — только до удаления Electron.

Границы слоёв, граф зависимостей и правила безопасности — `docs/architecture.md` (ADR 0020/0021).

## Требования

- Node.js `>=20.19.0 <25.0.0`, npm (см. `packageManager`)
- Rust `1.100.1` с `rustfmt` и `clippy` (ставится по `rust-toolchain.toml`), VS Build Tools 2022 (MSVC + Windows SDK), WebView2 Runtime

## Команды

```bash
npm install              # установка
npm run dev              # запуск Tauri в dev (Windows)
npm run dev:renderer     # Vite-сервер renderer (127.0.0.1:1420)
npm run build            # сборка Tauri (typecheck + boundaries + vite build + tauri build)
npm run build:unpack     # сборка без бандла
npm run build:win        # Windows-артефакт NSIS
npm run smoke            # smoke Tauri-сборки (scripts/smoke-tauri.mjs)
npm run check            # lint + format + boundaries + file-size + typecheck + vitest + check:rust
```

Rust-проверки по отдельности: `npm run check:rust:fmt`, `npm run check:rust:clippy`, `npm run check:rust:test`, агрегат `npm run check:rust`. До удаления Electron доступны `npm run dev:electron`, `npm run build:electron`, `npm run build:win:electron`.

Канонические имена скриптов и конфиги Tauri вводятся в инфраструктурном срезе (порядок срезов — #84).

## Структура

```
src-tauri/          # Main: Rust-ядро (ipc/, monitoring/, storage/, cleaner/, system/, security/, util/)
src/renderer/       # Renderer (React UI + applicationApi.ts)
src/shared/         # Shared контракты (@shared/*)
vite.config.ts      # Vite-конфиг renderer
tauri.conf.json     # конфигурация Tauri (окно, CSP, bundle NSIS)
docs/architecture.md  # слои, границы, проверки
docs/adr/           # архитектурные решения (0018–0021 — Tauri + Rust)
```

## Документация домена

- `CONTEXT.md` — глоссарий (Main, Application API Adapter, Renderer, Shared, Application API, Privileged API, IPC Channel/Contract/Result/Error, Application Log и др.)
- `docs/architecture.md` — слои Tauri + Rust, границы, безопасность окна, скрипты и проверки
- `docs/adr/0020-tauri-rust-layers-boundaries.md` — слои и границы Tauri + Rust
- `docs/adr/0021-ipc-contract-rust-shared.md` — IPC-контракт и синхронизация типов Rust ↔ Shared
- `docs/adr/0018-windows-metrics-sources-rust.md` — источники Windows-метрик в Rust
- `docs/adr/0019-storage-cleaner-rust.md` — Storage Scan и Cleaner на Rust
