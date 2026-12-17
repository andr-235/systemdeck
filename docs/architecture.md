# Архитектура Tauri + Rust (Main / Renderer / Shared)

Целевые границы слоёв SystemDeck после миграции с Electron на Tauri 2 + Rust (карта #72, ADR 0020/0021). Electron-слой (`src/main`, `src/preload`, electron-vite, electron-builder) остаётся в репозитории как legacy до паритета и удаляется; слой **заморожен**: правки — только удаление или исправление блокирующего бага по прямому указанию, рефакторинг/чистка дублей/форматирование/lint — в `src-tauri`, `src/renderer`, `src/shared`.

## Слои

- **Main** (`src-tauri/`) — Rust-ядро: владеет ОС, Tauri runtime, командами, мониторингом, Storage Scan, Cleaner и Application Log. Единственный слой с Privileged API (`tauri`, Win32, WMI, PDH, ФС, shell).
- **Renderer** (`src/renderer/`) — React UI без доступа к ОС и Tauri runtime. Импортирует только `Shared` и свой код; к системе — только через `window.api`.
- **Shared** (`src/shared/`) — кросс-слойные контракты: `type`/`interface`, `const` литералы и чистые хелперы без runtime-зависимостей от `@tauri-apps/*`, Electron и Node.
- **Application API Adapter** (`src/renderer/src/applicationApi.ts`) — единственный TS-модуль, импортирующий `@tauri-apps/api`; вызывает `invoke`/`listen` и выставляет `window.api: AppAPI`. Заменяет слой Preload (Preload в Tauri отсутствует; Electron-`src/preload` — замороженный legacy до удаления).
- **Rust-форма.** Один крейт `src-tauri` с модулями зеркально бывшему `src/main` (`ipc/`, `monitoring/`, `storage/`, `cleaner/`, `system/`, `security/`, `util/`). `main.rs` — только запуск, `lib.rs` — builder; чистая логика не зависит от крейта `tauri` (trait-границы для ФС/Shell/времени, `cargo test` без GUI).

## Граф зависимостей

```mermaid
graph TD
  Renderer --> Shared
  Adapter[Application API Adapter] --> Shared
  Adapter --> TauriAPI["@tauri-apps/api"]
  TauriAPI --> RustMain["Main: Rust-ядро src-tauri"]
  RustMain --> OS["Win32 / WMI / PDH / Tauri runtime"]
  Renderer -.->|запрещено| TauriAPI
  Renderer -.->|запрещено| RustMain
  Renderer -.->|запрещено| OS
  Shared -.->|запрещено| TauriAPI
  Shared -.->|запрещено| OS
```

## Разрешённые направления (таблица)

| Импортёр                                                       | Может импортировать                                                                              | Запрещено                                             |
| -------------------------------------------------------------- | ------------------------------------------------------------------------------------------------ | ----------------------------------------------------- |
| Application API Adapter (`src/renderer/src/applicationApi.ts`) | `@shared/**`, `@tauri-apps/api`                                                                  | react-компоненты, `src-tauri/**`, Electron            |
| `src/renderer/**` кроме адаптера                               | `@shared/**`, `react`, свой код                                                                  | `@tauri-apps/*`, `electron`, `node:*`, `src-tauri/**` |
| `src/shared/**`                                                | типы/`const`/`as const` + чистые хелперы (`toIpcError`, `ipcSuccess`/`ipcFailure`, `isIpcError`) | `@tauri-apps/*`, `electron`, `node:*`, любой слой     |
| `src-tauri/src/ipc/**`                                         | `tauri` (только `#[tauri::command]` и регистрация handler'ов), модули ядра                       | бизнес-логика в командах                              |
| `src-tauri/src/**` кроме `ipc/`                                | `std`, Win32/WMI/PDH-крейты, модули ядра                                                         | зависимость от крейта `tauri`                         |

Enforcement: `scripts/check-boundaries.mjs` переписывается на эти правила в инфраструктурном срезе (порядок срезов — #84); до удаления Electron в нём сохраняются и старые Electron-правила (`Renderer -/-> electron/node:*`, `Shared -/-> electron`, `contextBridge` только в `src/preload`).

## Безопасность окна

- `tauri.conf.json`: окно 900×670, title `SystemDeck`, label главного окна, CSP, `identifier: "com.systemdeck.app"`, `productName: "SystemDeck"`, `mainBinaryName: "SystemDeck"`; версия — из `package.json` (`"version": "../package.json"`).
- Capabilities минимальные: `core:default`, без JS-плагинов `fs`/`shell`/`opener`/`log`. Привилегированные операции — только через собственные `#[tauri::command]` в `ipc/`.
- Динамический харденинг — в Rust-билдере окна: `on_navigation`, `on_permission_request`, `on_new_window`, `on_download`.
- Application Log пишет Rust-ядро (`app_log_dir()` Tauri, `%LOCALAPPDATA%\<bundle_id>\logs`), Log Redaction сохраняется. Полный `stack`/`io::Error`/HRESULT остаётся в логе, через IPC пересекает только `IpcError` (`{ code, message }`, ADR 0021).
- CSP: `tauri.conf.json`; dev-плагин снятия CSP-meta переносится в отдельный `vite.config.ts` renderer'а.

## Application API Adapter

- Единственное место с `@tauri-apps/api` (`invoke(command, args)`, `listen(event, cb) → Unsubscribe`).
- Экспонит только `window.api: AppAPI` (тип из `src/shared/api.ts`); форма `AppAPI` и моки в Renderer-тестах не меняются.
- Неожиданный reject Tauri (десериализация аргументов, ACL, panic) нормализуется в `{ ok: false, error: { code: 'INTERNAL', message: 'Internal error' } }` и логируется.
- Zod в адаптере допустим только как UX-валидация, не как граница доверия.

## Shared и Rust-контракт

- `src/shared/api.ts` — `AppAPI`; `src/shared/ipc/*` — `IpcResult`/`IpcError`, `IPC_ERROR_CODES`, `IpcContracts`, `IPC_CHANNELS` (snake_case-имена Tauri-команд) и `IPC_PUSH_CHANNELS` (`systemdeck:push:*`), `SHARED_CONTRACT_VERSION` + `ping`-drift-check.
- `Shared` — единственный источник TS-типов; Rust-структуры зеркалятся вручную serde-структурами (`Deserialize`/`Serialize`) с тестами-зеркалами (ADR 0021, без `specta`/`tauri-specta`).
- Запрещены `import '@tauri-apps/api'`, `import 'electron'`, `import 'node:*'`, runtime-зависимости от Tauri/Electron. Алиас `@shared/*` резолвится в tsconfig и `vite.config.ts`.

## Rust-ядро и гейты

- `edition = "2024"`, `rust-toolchain.toml` с фиксацией `1.100.1` и `components = ["rustfmt", "clippy"]`.
- `cargo fmt --check` (rustfmt `max_width = 100`), `cargo clippy --all-targets --locked -- -D warnings`, `cargo test --locked` входят в `npm run check` (`check:rust:fmt`, `check:rust:clippy`, `check:rust:test`, агрегат `check:rust`).
- `check:file-size` 80 строк — только для Renderer `.tsx`; для `.rs` жёсткого лимита нет (тесты `#[cfg(test)]` inline), правило «одна ответственность на файл» сохраняется. Baseline не растёт.
- Тяжёлые команды — async Tauri-команды через `spawn_blocking`/`spawn`; WMI/PDH-воркеры и STA-поток Shell — выделенные `std::thread` (ADR 0018/0019).

## Мониторинг

- Источники метрик реализуют `MonitorSource<T>` (`monitoring/cache.rs`): статика и кэш — `CachedMonitor<T>`, чтение с fallback — `ReadMonitor<T>`, eager-probe — `ProbeMonitor<T>`.
- WMI-источники строятся через `WmiQuerySource<T>` (`monitoring/wmi_worker.rs`, namespace `Cimv2`/`RootWmi`), PDH-источники — через `PdhQuerySource<T>` (`monitoring/pdh_worker.rs`); таймаут и fallback задаются один раз в обёртке.
- Общие тестовые фейки и проверки ошибок — в `util/test_support.rs` (`FakeSource`, `CountingSource`, `FakeProcessBackend`); новые модули не заводят собственные `*Source`-трейты и дублирующие тесты кэша/таймаута.

## Скрипты, сборка и упаковка

- `vite.config.ts` renderer'а: `root: src/renderer`, алиасы `@renderer`/`@shared`, `server.host: '127.0.0.1'`, `port: 1420`, `strictPort: true`, watch игнорирует `src-tauri/**`. В `tauri.conf.json`: `build.devUrl: "http://127.0.0.1:1420"`, `frontendDist: "../dist"`, `beforeDevCommand: "npm run dev:renderer"`, `beforeBuildCommand: "npm run build:renderer"`.
- `package.json`: `dev` → `tauri dev`, `dev:renderer` → `vite`, `build:renderer` → `npm run typecheck && npm run check:boundaries && vite build`, `build` → `tauri build`, `build:unpack` → `tauri build --no-bundle`, `build:win` → `tauri build`, `smoke` → `node scripts/smoke-tauri.mjs`; до удаления Electron — `dev:electron`, `build:electron`, `build:win:electron`.
- Бандл Windows: `bundle.targets: ["nsis"]`, `installMode: currentUser`, `webviewInstallMode` по умолчанию (`downloadBootstrapper`), имя артефакта по умолчанию `SystemDeck_{version}_x64-setup.exe`, ярлык — дефолтный чекбокс финишной страницы. Иконки — `tauri icon resources/icon.png` → `src-tauri/icons/`.
- Подпись, auto-update и релизный workflow — вне области миграции.

## Проверки

```bash
npm run lint              # eslint flat, no-restricted-imports
npm run format:check      # prettier --check
npm run check:boundaries  # границы слоёв
npm run check:file-size   # лимит 80 строк для Renderer .tsx
npm run typecheck         # tsc по проектам
npm run test              # vitest projects
npm run check:rust        # cargo fmt --check + clippy + test (src-tauri)
npm run check             # всё перечисленное выше
npm run smoke             # сборка tauri --debug --no-bundle + smoke-харнесс
```

- Smoke (`scripts/smoke-tauri.mjs`): сборка `tauri build --debug --no-bundle`, запуск бинарника с `SYSTEMDECK_SMOKE=1` и `SYSTEMDECK_SMOKE_RESULT=<path>`; Rust после загрузки webview выполняет проверки через `window.api` (`api` есть, `ping` с `SHARED_CONTRACT_VERSION` → `matched`, `system.getInfo` ok, форма `storage` API) и пишет JSON-результат в файл; Node ждёт выхода (таймаут 60 с) и читает файл. В `npm run check` не входит.
- Дубли: локальный `jscpd` через команду OpenCode `/dup-scan` (по умолчанию `src` и `src-tauri`, `--min-lines 8 --min-tokens 60 --ignore-identifiers=consistent`, зависимости/сборки/сгенерированные файлы/внешние тесты исключены, но inline Rust `#[cfg(test)]` сканируются; `tests` в аргументах включает тесты; явные пути — относительно корня проекта). В `npm run check` не входит, т.к. `jscpd` не в зависимостях.
- CI (`.github/workflows/ci.yml`, `windows-latest`, PR и push в `main`): `checkout` → `setup-node` (Node из `engines`, `cache: npm`) → `dtolnay/rust-toolchain@1.100.1` (`rustfmt`, `clippy`) → `Swatinem/rust-cache@v2` (`workspaces: src-tauri -> target`) → `npm ci` → `npm run check` → `npm run smoke`.
- Smoke обязателен при изменениях runtime-кода Main (Rust: команды, IPC, системные операции), Application API Adapter, IPC или запуска Tauri/Electron. Если diff затронул только `#[cfg(test)]`-код Rust, достаточно `npm run check`.
