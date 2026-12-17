# IPC-контракт Rust ↔ Shared и синхронизация типов

Миграция SystemDeck на Tauri 2 + Rust (#72). Решили: `Shared` остаётся единственным источником TS-типов (`src/shared/ipc/*`, `src/shared/api.ts`), Rust-структуры зеркалятся вручную; `IpcContracts`, `IpcResult`, `IPC_ERROR_CODES`, `SHARED_CONTRACT_VERSION` и `ping`-drift-check сохраняются; имена команд переходят в snake_case, push-события сохраняют префикс `systemdeck:push:*`.

## Решение

- **Контракты и версия.** `IpcResult`/`IpcError` — форма ответа всех команд. `ping` возвращает `SHARED_CONTRACT_VERSION` и ловит расхождение в dev (`devUrl`); в инфраструктурном срезе версия поднимается до `'sd-026'` (инкремент при смене контрактов, ADR 0003).
- **Типизация Rust ↔ TS.** Ручная синхронизация: TS-типы в `Shared`, зеркальные serde-структуры (`Deserialize`/`Serialize`) в Rust. `specta`/`tauri-specta` не вводим (proc-macro-зависимость и generated-код внутри границ `Shared`/Adapter); пересмотреть при росте контракта.
- **Имена и транспорт.** `IPC_CHANNELS` переименовывается в snake_case-имена Tauri-команд (`ping`, `report_renderer_error`, `cpu_info`, `system_info`, `gpu_info`, `live_subscribe`, `live_unsubscribe`, `process_terminate`, `storage_scan_start`, `storage_scan_get`, `storage_scan_cancel`, `cleaner_preview`, `cleaner_delete`, `cleaner_cancel`) — один словарь имён в `Shared`. Push-события сохраняют `IPC_PUSH_CHANNELS` с префиксом `systemdeck:push:*`. Единственное место `@tauri-apps/api` — Application API Adapter: он вызывает `invoke(command, args)` и `listen(event, cb) → Unsubscribe`; `window.api: AppAPI` не меняется.
- **Ошибки на границе.** Rust-команды возвращают конверт `IpcResult<T>` (Tauri-`Ok` всегда, доменные ошибки внутри `{ ok: false, error }`); `stack` границу не пересекает. Adapter нормализует неожиданный reject Tauri (десериализация аргументов, ACL, panic) в `{ ok: false, error: { code: 'INTERNAL', message: 'Internal error' } }` и логирует; Rust-обёртка `with_safe_handler` логирует полный stack только в Rust-ядре и мапит `throw` → `IpcError`.
- **Валидация входа в Rust.** Типизированные `Deserialize`-структуры аргументов + явные семантические проверки (`volumeId` — фиксированный том, `pid`, категории, кламп `intervalMs` [500, 5000]) с `VALIDATION_FAILED`; rate-limit 20/с на команду — в Rust-обёртке. Zod в adapter — только UX, не граница доверия; JSON Schema/schemars не вводим.
- **Lifecycle Live Scan/Cleaner.** Протокол `AppAPI` сохраняется: `live_subscribe`/`live_unsubscribe` — команды, push через Tauri events (`emit_to("main", …)`); adapter `listen` возвращает `unlisten`, `unsubscribe` снимает listener и останавливает планировщик; `storage_scan_cancel` выставляет общий `AtomicBool`/CancellationToken активного Scan; `cleaner_cancel` — по `operationId`. `Channel<T>` не используем (одно окно, протокол уже под это заточен). Пауза live-такта при скрытии/уничтожении окна — на стороне Rust.
- **`reportRendererError.scope`.** Сокращается до `'renderer'` (Preload как слой уходит, adapter живёт в Renderer); Rust логирует с соответствующим scope.
- **Тесты.** `window.api: AppAPI` не меняется → Renderer-тесты на моках `window.api` не трогаем; preload-тесты заменяются тестами `applicationApi` на моках `@tauri-apps/api/core` и `@tauri-apps/api/event`; Vitest-тесты `src/main/ipc` переносятся в Rust unit-тесты.

## Considered Options

- **`specta`/`tauri-specta`** — автогенерация типов, но proc-macro-зависимость и generated-код внутри границ `Shared`/Adapter; при 14 командах и 4 push-типах ручная синхронизация с тестами дешевле.
- **Push через `Channel<T>`** — избыточен для одного окна и уже принятого протокола `AppAPI`.
- **Валидация только в adapter (Zod)** — Renderer не граница доверия; типизированный `Deserialize` и семантические проверки обязательны в Rust.
- **Оставить имена каналов `systemdeck:*`** — Tauri-команды вызываются по имени, поэтому словарь имён становится snake_case-именами команд, а префикс остаётся только у push-событий.

## Consequences

- `src/shared/ipc/channels.ts`, `contracts.ts`, `api.ts` и adapter обновляются в инфраструктурном срезе; `SHARED_CONTRACT_VERSION` растёт при смене контрактов.
- Ошибки десериализации/ACL/panic нормализуются в adapter в `INTERNAL`, полный текст остаётся в Rust Application Log.
- Ручная синхронизация типов требует тестов-зеркал на каждую команду и push-тип; при росте контракта решение пересматривается.
