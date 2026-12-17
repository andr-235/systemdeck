# Исследование: упаковка и тестирование Tauri 2 на Windows

Тикет: #76 (wayfinder:research, часть #72). Дата: 2026-12-17.
Статус: факты и варианты по официальной документации и исходникам, **без финальных решений**.

## Как проверялось и границы

- Источники: официальная документация Tauri 2 (`v2.tauri.app`), docs.rs `tauri 2.13.1`,
  исходники `tauri-bundler` (ветка `dev`), документация GitHub Actions, Cargo / Clippy / rustfmt,
  README `tauri-action`.
- Эксперименты **не запускались**: `cargo` и `rustc` в окружении отсутствуют (`cargo: not found`,
  `rustc: not found`), установка toolchain запрещена условиями задачи. Поэтому фактические размеры
  бинарника/инсталлятора и время сборки SystemDeck на Tauri не измерены (см. раздел 10).
- Файлы `src/`, конфиги проекта и CI не изменялись; добавлен только этот отчёт.

## 1. Текущий паритет Electron в репозитории

Краткая фиксация того, что нужно повторить (по `package.json`, `electron-builder.yml`,
`scripts/smoke-electron.mjs`, `electron.vite.config.ts`):

| Область | Сейчас в SystemDeck |
| --- | --- |
| Стек | Electron 39, electron-vite 5, Vite 7, React 19, TypeScript 5.9, electron-builder 26 |
| Идентификаторы | `productName: SystemDeck`, `version: 0.1.0`, `appId: com.systemdeck.app` |
| Windows-сборка | `npm run build:win` = `npm run build && electron-builder --win`; `build:unpack` = `--dir` |
| NSIS | `artifactName: ${productName}-${version}-setup.${ext}`, `shortcutName`/`uninstallDisplayName` = `${productName}`, `createDesktopShortcut: always`, `win.executableName: SystemDeck`, `win.icon: resources/icon.png` |
| Проверки | `npm run check` = `lint && format:check && check:boundaries && check:file-size && typecheck && test` |
| Smoke | `npm run smoke` = `npm run build && node scripts/smoke-electron.mjs`: запуск `out/main/index.js` с `SYSTEMDECK_SMOKE=1`, main после `did-finish-load` печатает `SMOKE: ok\|fail <json>`, скрипт проверяет stdout и exit code с таймаутом 60 с |
| CI | `.github/workflows` в репозитории отсутствуют |

## 2. CLI и npm-скрипты Tauri 2

Факты из [CLI reference](https://v2.tauri.app/reference/cli/) и [Create a Project](https://v2.tauri.app/start/create-project/):

- CLI ставится как devDependency пакета: `npm install -D @tauri-apps/cli@latest`;
  стандартный вызов из документации — `npm run tauri dev` / `npm run tauri build`
  (в `package.json` нужен скрипт `"tauri": "tauri"` или `npx tauri`).
- Команды: `init`, `dev`, `build`, `bundle`, `icon`, `info`, `add`/`remove`, `signer`, `migrate` и др.
- `tauri dev` запускает `build.beforeDevCommand`, использует `build.devUrl`, компилирует Rust
  и открывает окно; следит за `src-tauri` и зависимыми крейтами workspace.
- `tauri build` запускает `beforeBuildCommand`, собирает release-бинарник, затем
  `beforeBundleCommand` и бандлы; генерирует инсталляторы.
- `beforeDevCommand`, `beforeBuildCommand`, `beforeBundleCommand` выполняются через shell:
  `sh -c` на Linux/macOS и `cmd /S /C` на Windows. Рабочий каталог по умолчанию — папка
  фронтенда: каталог запуска CLI, если там есть `package.json`, иначе первая подпапка до двух
  уровней с `package.json`, иначе родитель `src-tauri`. Можно задать объект `{ "script": "...",
  "cwd": "..." }` ([Develop](https://v2.tauri.app/develop/)).
- Для хуков задаются env-переменные `TAURI_ENV_PLATFORM`, `TAURI_ENV_ARCH`, `TAURI_ENV_FAMILY`,
  `TAURI_ENV_PLATFORM_VERSION`, `TAURI_ENV_TARGET_TRIPLE`, а также `TAURI_ENV_DEBUG=true` для debug
  ([Configuration](https://v2.tauri.app/reference/config/)).

Кандидаты скриптов (не решение):

```json
{
  "scripts": {
    "tauri": "tauri",
    "dev": "tauri dev",
    "build": "npm run typecheck && npm run check:boundaries && tauri build",
    "build:unpack": "tauri build --no-bundle",
    "build:win": "tauri build",
    "smoke": "..."
  }
}
```

## 3. `tauri dev` с Vite

Факты:

- Tauri не навязывает фронтенд-фреймворк: любой Vite-проект подключается через `build.devUrl`
  и `build.beforeDevCommand`, а прод-ассеты — через `build.frontendDist`
  ([Develop](https://v2.tauri.app/develop/), [Configuration](https://v2.tauri.app/reference/config/)).
- Пример из документации: `build.devUrl: "http://localhost:3000"`, `beforeDevCommand: "npm run dev"`.
  Для Vite по умолчанию используется `http://localhost:5173` ([Create a Project](https://v2.tauri.app/start/create-project/)).
- В `vite.config.ts` рекомендуется `server.watch.ignored: ["**/src-tauri/**"]`, чтобы Vite не
  следил за Rust-каталогом; для мобильных шаблонов также встречается `clearScreen: false`,
  `port: 1420`, `strictPort: true` ([Create a Project](https://v2.tauri.app/start/create-project/),
  [Develop](https://v2.tauri.app/develop/)).
- Первый запуск `tauri dev` может занять **несколько минут** на скачивание и сборку Rust-пакетов;
  дальше они кешируются и пересобирается только изменённое ([Develop](https://v2.tauri.app/develop/)).
- `tauri dev` следит за `src-tauri`; отключается через `--no-watch`, игнор-файлы — `.taurignore`
  (синтаксис как `.gitignore`). DevTools: правый клик → Inspect или `Ctrl+Shift+I` на Windows/Linux.
- Встроенный dev-сервер Tauri для статики не поддерживает взаимную аутентификацию/шифрование;
  не использовать в недоверенных сетях ([Develop](https://v2.tauri.app/develop/)).
- `frontendDist` на Windows: абсолютный путь вида `D:\dist` парсится как URL со схемой `d`;
  для абсолютного пути нужен префикс `\\?\` и экранирование обратных слэшей
  (`"frontendDist": "\\\\?\\D:\\path\\to\\dist"`). Относительный путь `../dist` работает обычно
  ([Develop](https://v2.tauri.app/develop/)).

Кандидат конфигурации `src-tauri/tauri.conf.json` (не решение; имена скриптов условны):

```json
{
  "build": {
    "beforeDevCommand": "npm run dev:renderer",
    "devUrl": "http://localhost:5173",
    "beforeBuildCommand": "npm run build:renderer",
    "frontendDist": "../dist"
  }
}
```

Замечание по текущему репозиторию: `electron.vite.config.ts` описывает три конфигурации
(`main`, `preload`, `renderer`), а renderer использует `@vitejs/plugin-react`, алиасы
`@renderer`/`@shared`, host `127.0.0.1` и плагин снятия CSP в dev. Для Tauri понадобится отдельная
Vite-конфигурация только под renderer (либо переиспользование renderer-части); это отдельное
решение по миграции, здесь только зафиксировано как зависимость.

## 4. `tauri build`, NSIS и WebView2

### 4.1 Что делает `tauri build`

- `tauri build` собирает release-бинарник, запускает `beforeBuildCommand` до сборки и
  `beforeBundleCommand` перед бандлингом ([CLI](https://v2.tauri.app/reference/cli/)).
- Полезные флаги: `--debug`, `--no-bundle` (только бинарник), `--bundles <...>`, `--config`,
  `--target`, `--features`, `--ci`, `--no-sign`, `--no-binary-patching`
  ([CLI](https://v2.tauri.app/reference/cli/)).
- Выход для NSIS: `src-tauri/target/release/bundle/nsis/`; имя файла по умолчанию формируется
  в `tauri-bundler` как `{productName}_{version}_{arch}-setup.exe`
  ([исходник `nsis/mod.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/mod.rs)).
  Для SystemDeck 0.1.0 x64 это будет `SystemDeck_0.1.0_x64-setup.exe` (не проверено сборкой).
- `bundle.targets` по умолчанию `"all"`; поддерживаются `nsis`, `msi`, `deb`, `rpm`, `appimage`,
  `pacman`, `app`, `dmg` ([Configuration](https://v2.tauri.app/reference/config/)).
  На Windows `"all"` включает MSI и NSIS; MSI строится только на Windows и требует optional
  feature VBSCRIPT ([Windows Installer](https://v2.tauri.app/distribute/windows-installer/),
  [Prerequisites](https://v2.tauri.app/start/prerequisites/)).
- На Windows Tauri сам скачивает и кеширует NSIS 3.13 и плагин `nsis_tauri_utils`, если
  `makensis` не найден (с проверкой хешей); путь можно задать через `NSIS_PATH`
  ([исходник `nsis/mod.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/mod.rs)).
  Опция `bundle.useLocalToolsDir: true` кеширует инструменты в `target/.tauri/`, а не в
  пользовательском кеше; оговорён случай сборки под Windows `SYSTEM` (CI-сервис), где
  пользовательский кеш попадает в `C:\Windows\System32`
  ([Configuration](https://v2.tauri.app/reference/config/)).

### 4.2 Сопоставление с текущим `electron-builder.yml`

| electron-builder.yml | Tauri 2 (документированный аналог) | Комментарий |
| --- | --- | --- |
| `appId: com.systemdeck.app` | `identifier: "com.systemdeck.app"` (верхний уровень) | Обязателен; только `A-Za-z0-9`, `-`, `.`; дефолт `com.tauri.dev` отклоняется `tauri build` |
| `productName: SystemDeck` | `productName: "SystemDeck"` (верхний уровень) | Задаёт имена инсталляторов, каталог установки, папку меню «Пуск», ключ реестра; паттерн `^[^/\:*?"<>|]+$` |
| `version: 0.1.0` (из `package.json`) | `version: "0.1.0"` или путь к `package.json` | Можно `"version": "../package.json"`; если не задано — берётся из `Cargo.toml` |
| `win.executableName: SystemDeck` | `mainBinaryName: "SystemDeck"` (без `.exe`) или имя bin в `Cargo.toml` | По умолчанию берётся имя бинарника cargo |
| `win.icon: resources/icon.png` | `bundle.icon: ["icons/32x32.png", "icons/128x128.png", "icons/128x128@2x.png", "icons/icon.ico", ...]` | Для Windows нужен `.ico`; `tauri icon <png/svg>` генерирует набор иконок в `src-tauri/icons`; требования к `.ico`: слои 16/24/32/48/64/256 px, PNG — квадрат RGBA 32-bit; отдельно есть `bundle.windows.nsis.installerIcon` и `uninstallerIcon` |
| `nsis.artifactName: ${productName}-${version}-setup.${ext}` | Поля `artifactName` в `NsisConfig` нет | По умолчанию `{productName}_{version}_{arch}-setup.exe`; переименование — через кастомный шаблон/хук или `releaseAssetNamePattern` в `tauri-action` (переменные `[name]`, `[version]`, `[platform]`, `[arch]`, `[ext]`, `[setup]` и др.) |
| `nsis.shortcutName` / `uninstallDisplayName` | Отдельных полей в `NsisConfig` нет | Шаблон использует `PRODUCTNAME` для ярлыка `${PRODUCTNAME}.lnk` и `DisplayName` в Add/Remove Programs; есть `startMenuFolder` для группировки ярлыков |
| `nsis.createDesktopShortcut: always` | По умолчанию галочка «создать ярлык на рабочем столе» на финальной странице и автосоздание в silent/passive | Шаблон использует `MUI_FINISHPAGE_SHOWREADME` с функцией `CreateOrUpdateDesktopShortcut`; принудительное поведение/отключение — через `NSIS_HOOK_PREFINISHPAGE` (`!undef ...`) или кастомный шаблон |
| `files` / `asarUnpack: resources/**` | `frontendDist` встраивает ассеты в бинарник; `bundle.resources` кладёт файлы в `$RESOURCE` | Аналога asar нет; ресурсы можно задать списком или map «источник → путь назначения» |
| `publish: generic` | Плагин `tauri-plugin-updater` (см. раздел 8) | Сейчас out of scope |

Источники: [Configuration](https://v2.tauri.app/reference/config/),
[App Icons](https://v2.tauri.app/develop/icons/),
[исходник NSIS `mod.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/mod.rs),
[шаблон `installer.nsi`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi),
[tauri-action README](https://github.com/tauri-apps/tauri-action).

### 4.3 Настройки NSIS в Tauri 2

По [Configuration / `NsisConfig`](https://v2.tauri.app/reference/config/#nsisconfig) и
[Windows Installer](https://v2.tauri.app/distribute/windows-installer/):

- `installMode`: `currentUser` (по умолчанию; `%LOCALAPPDATA%\ProductName`, `HKCU`, без админа),
  `perMachine` (`Program Files`, `HKLM`, нужен админ), `both` (выбор пользователя, нужен админ
  даже для current user). В шаблоне это видно по `RequestExecutionLevel` и путям установки.
- `compression`: `lzma` (по умолчанию), `zlib`, `bzip2`, `none`.
- `languages`: по умолчанию `["English"]`; `displayLanguageSelector` по умолчанию `false`
  (язык ОС, иначе первый из списка; выбор языка доступен, только если языков > 1 и флаг включён).
- `installerHooks`: путь к `.nsh` с макросами `NSIS_HOOK_PREINSTALL`,
  `NSIS_HOOK_POSTINSTALL`, `NSIS_HOOK_PREUNINSTALL`, `NSIS_HOOK_POSTUNINSTALL`,
  `NSIS_HOOK_PREFINISHPAGE` (добавлен в актуальном шаблоне).
- `startMenuFolder`, `headerImage` (150×57), `sidebarImage` (164×314), `template`,
  `installerIcon`, `uninstallerIcon`, `uninstallerHeaderImage`, `customLanguageFiles`.
- `bundle.windows.allowDowngrades` по умолчанию `true` (поведение при установке более старой
  версии поверх новой).
- Шаблон NSIS поддерживает флаги установщика `/P` (passive), `/S` (silent через стандартный NSIS),
  `/NS` (без ярлыков), `/UPDATE`, `/R` и `/ARGS` (запуск приложения после установки),
  `/DELETEAPPDATA` — полезно для будущих автоматизированных проверок установки
  ([шаблон `installer.nsi`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi)).

### 4.4 WebView2

`bundle.windows.webviewInstallMode` по умолчанию — `{ "type": "downloadBootstrapper", "silent": true }`
([Configuration](https://v2.tauri.app/reference/config/)). Варианты из
[Windows Installer](https://v2.tauri.app/distribute/windows-installer/#webview2-installation-options):

| Режим | Нужен интернет | Доп. размер инсталлятора | Примечание |
| --- | --- | --- | --- |
| `downloadBootstrapper` | Да | 0 MB | По умолчанию; не рекомендуется для Windows 7 через `.msi` |
| `embedBootstrapper` | Да | ~1.8 MB | Лучше совместимость с Windows 7 для `.msi` |
| `offlineInstaller` | Нет | ~127 MB | Встраивает offline-установщик WebView2 |
| `fixedVersion` | Нет | ~180 MB | Встраивает фиксированную версию WebView2 (`path` обязателен) |
| `skip` | Нет | 0 MB | Не рекомендуется: приложение не работает без runtime |

- На Windows 10 (апрель 2018 / 1803+) и Windows 11 WebView2 runtime поставляется в составе ОС;
  для разработки на более старых версиях его нужно ставить отдельно
  ([Prerequisites](https://v2.tauri.app/start/prerequisites/),
  [Windows Installer](https://v2.tauri.app/distribute/windows-installer/)).
- `bundle.windows.minimumWebview2Version` заставляет установщик проверить версию и запустить
  bootstrapper, если она старше.
- Для **updater-бандла** Tauri всегда использует `downloadBootstrapper`, независимо от
  выбранного `webviewInstallMode` (видно в `nsis/mod.rs`; отмечено и в Configuration).
- На Linux-странице CLI reference у `--bundles` в possible values отображаются только
  `deb,rpm,pacman,appimage` — это похоже на артефакт генерации страницы под Linux; конфиг
  `bundle.targets` документирует `nsis`/`msi`. Синтаксис `--bundles nsis` на Windows стоит
  проверить при реализации.

### 4.5 Размер и время сборки

Документированные факты:

- Первый `tauri dev` может занять несколько минут на загрузку/сборку Rust-пакетов, последующие —
  быстрее за счёт кеша ([Develop](https://v2.tauri.app/develop/)).
- Установщик растёт на величины из таблицы WebView2 (0 / ~1.8 / ~127 / ~180 MB) в зависимости от
  режима; NSIS по умолчанию сжимает LZMA.
- [App Size](https://v2.tauri.app/concept/size/) рекомендует для release-профиля Cargo:
  `codegen-units = 1`, `lto = true`, `opt-level = "s"` (или `3` для скорости), `panic = "abort"`,
  `strip = true`; для dev — `incremental = true`. Эти опции уменьшают размер, но увеличивают время
  release-сборки. Также `build.removeUnusedCommands: true` удаляет команды плагинов, не разрешённые
  в ACL (нужны `tauri@2.4`, `tauri-build@2.1`, `tauri-plugin@2.1`, `tauri-cli@2.4`).
- Ассеты фронтенда при `frontendDist` встраиваются в бинарник приложения
  ([Configuration](https://v2.tauri.app/reference/config/)).

Непроверенное: реальный размер `.exe`/NSIS-инсталлятора SystemDeck, время холодной/тёплой
сборки и dev-старта, а также сравнение с текущей Electron-сборкой — замеры не выполнялись
(нет Rust-тулчейна, установка запрещена). Это кандидат на отдельный замер после появления
Tauri-каркаса.

## 5. Rust-проверки в `npm run check`

### 5.1 Команды и инструменты

- Предварительные условия Windows: Microsoft C++ Build Tools («Desktop development with C++»),
  WebView2 Runtime и Rust через `rustup` ([Prerequisites](https://v2.tauri.app/start/prerequisites/)).
  `cargo fmt` — внешняя команда/компонент toolchain, может требовать `rustup component add rustfmt`
  ([cargo-fmt](https://doc.rust-lang.org/cargo/commands/cargo-fmt.html),
  [rustfmt README](https://github.com/rust-lang/rustfmt#on-the-stable-toolchain)).
- `cargo test` компилирует и запускает unit-, integration- и doc-тесты; код возврата 101 при
  ошибке; `--manifest-path` задаёт путь к `Cargo.toml`; `--locked` проверяет соответствие
  `Cargo.lock` ([cargo-test](https://doc.rust-lang.org/cargo/commands/cargo-test.html)).
- `cargo clippy` запускает линтер; для CI документация Clippy рекомендует `CARGO_BUILD_WARNINGS=deny
  cargo clippy` (Cargo 1.97+) или `cargo clippy -- -Dwarnings` для старых версий; отмечено, что
  `-D warnings` инвалидирует кеш сборки ([Clippy usage](https://doc.rust-lang.org/clippy/usage.html)).
- `cargo fmt --all -- --check` (или `cargo fmt --check` в актуальном cargo-fmt) возвращает 0, если
  форматирование не требует изменений, и 1 иначе; `--manifest-path` поддерживается
  ([rustfmt README](https://github.com/rust-lang/rustfmt#checking-style-on-a-ci-server),
  [cargo-fmt](https://doc.rust-lang.org/cargo/commands/cargo-fmt.html),
  [исходник cargo-fmt](https://github.com/rust-lang/rustfmt/blob/master/src/cargo-fmt/main.rs)).

Кандидаты команд из корня репозитория (не решение):

```json
{
  "scripts": {
    "check:rust:fmt": "cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check",
    "check:rust:clippy": "cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings",
    "check:rust:test": "cargo test --manifest-path src-tauri/Cargo.toml --locked",
    "check": "npm run lint && npm run format:check && npm run check:boundaries && npm run check:file-size && npm run typecheck && npm run test && npm run check:rust:fmt && npm run check:rust:clippy && npm run check:rust:test"
  }
}
```

Оговорки к кандидату:

- `-D warnings` в `check:rust:clippy` vs `CARGO_BUILD_WARNINGS=deny` (через `.cargo/config.toml`
  или env) — вопрос grilling: первый проще в npm-скрипте на Windows, второй рекомендован
  Clippy для CI и не ломает кеш.
- `--locked` в `cargo test` — кандидат для CI; локально может мешать при обновлении зависимостей.
- `cargo fmt` с `--manifest-path` и `--all` — проверить на выбранной версии rustfmt (по исходнику
  поддерживается).

### 5.2 Тесты Tauri без GUI

- `tauri::test` (feature `test`, модуль помечен как unstable по состоянию на docs.rs 2.13.1):
  `mock_builder`, `mock_context`, `noop_assets`, `get_ipc_response`, `assert_ipc_response`;
  позволяют вызывать IPC-команды и проверять ответы без нативного webview
  ([docs.rs tauri::test](https://docs.rs/tauri/latest/tauri/test/index.html),
  [Tests](https://v2.tauri.app/develop/tests/)).
- Для frontend-тестов: `@tauri-apps/api/mocks` — `mockIPC`, `mockWindows`, `clearMocks`;
  пример на Vitest + jsdom; события поддерживаются частично с 2.7.0 (`shouldMockEvents`),
  `emitTo`/`emit_filter` пока не поддерживаются
  ([Mock Tauri APIs](https://v2.tauri.app/develop/tests/mocking/)).
- Tauri явно разделяет unit/integration с mock runtime и E2E через WebDriver; mock runtime
  не исполняет нативные библиотеки webview ([Tests](https://v2.tauri.app/develop/tests/)).

## 6. Чем заменить `npm run smoke` без ручного клика

Текущий smoke проверяет реальный запуск Electron-приложения и preload-мост. Варианты для Tauri:

### Вариант A. Официальный E2E через WebDriver

Факты ([Tests](https://v2.tauri.app/develop/tests/),
[WebDriver](https://v2.tauri.app/develop/tests/webdriver/),
[Manual setup](https://v2.tauri.app/develop/tests/webdriver/manual-setup/),
[CI](https://v2.tauri.app/develop/tests/webdriver/ci/)):

- Рекомендуемый путь — WebdriverIO + `@wdio/tauri-service`; работает на Windows, Linux и macOS.
- По умолчанию сервис поднимает **встроенный WebDriver-сервер** внутри приложения, внешний
  драйвер не нужен (это же путь для macOS). Для него нужен плагин `tauri-plugin-wdio-webdriver`
  (обязателен для `embedded`); `tauri-plugin-wdio` даёт доступ к бэкенду (`browser.tauri.execute()`),
  мок IPC и захват логов. Провайдер `tauri-driver` (Windows/Linux) и `crabnebula` — альтернативы.
- Есть **browser mode**: запуск Tauri-фронтенда в обычном Chrome против Vite dev-сервера без
  Tauri-бинарника, драйвера и плагинов, с перехватом `invoke()` — для быстрых renderer-тестов.
- Прямое управление `tauri-driver`: `cargo install tauri-driver --locked`; на Windows нужен
  `msedgedriver.exe` той же версии, что установленный Edge (иначе набор тестов может зависнуть);
  `tauri-driver` ищет его в `PATH` или принимает `--native-driver`; для загрузки подходящего
  драйвера документация предлагает `msedgedriver-tool`
  (`cargo install --git https://github.com/chippers/msedgedriver-tool`).
- В CI-примере документации для Windows: установка `msedgedriver-tool`, `cargo install tauri-driver
  --locked`, `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2`, `cargo test` до WebDriver,
  Node, установка зависимостей и запуск тестов.

### Вариант B. Собственный smoke-харнесс по аналогии с текущим `smoke-electron.mjs`

Идея: собрать приложение (`tauri build --no-bundle` или debug), запустить бинарник
`SystemDeck.exe` из Node-скрипта с переменной окружения/аргументом (например,
`SYSTEMDECK_SMOKE=1`), в Rust после загрузки webview выполнить проверку (команда/IPC, чтение
источника метрик, проверка окна), напечатать строку `SMOKE: ok|fail <json>` и завершиться с
кодом 0/1; Node-скрипт парсит stdout и держит таймаут.

Это не документированный Tauri-механизм, а перенос текущего подхода; требует проверки:

- На Windows GUI-приложение может не иметь консоли/надёжно отдавать stdout в зависимости от
  subsystem (`windows` vs `console`); надёжность чтения stdout из GUI-процесса нужно проверить
  экспериментом. Запасные варианты: файл-маркер с результатом, код возврата, именованный канал.
- Нужно решение, где выполнять probe: в `setup`/`on_window_event` после загрузки или через
  invoke из renderer (тогда дополнительно проверяется IPC-мост, как сейчас preload).
- Smoke на установленном NSIS-инсталляторе возможен через silent/passive-флаги (`/S` или `/P`,
  `/NS`) из шаблона NSIS, но это отдельный сценарий от запуска unpacked-бинарника.

### Вариант C. Headless-проверки без запуска окна

- Rust: `tauri::test::mock_builder` + `get_ipc_response` — проверка команд и контрактов без
  webview ([docs.rs tauri::test](https://docs.rs/tauri/latest/tauri/test/index.html)).
- Renderer: `mockIPC`/`mockWindows` в Vitest — проверка вызовов `invoke()` и обработчиков
  ([Mock Tauri APIs](https://v2.tauri.app/develop/tests/mocking/)).
- Это дополняет, но не заменяет проверку реального запуска бинарника.

## 7. CI GitHub Actions: варианты

Факты:

- Стандартный `windows-latest`: для публичных репозиториев 4 CPU / 16 GB RAM / 14 GB SSD;
  для приватных — 2 CPU / 8 GB / 14 GB SSD. Windows-VM работают от администратора с отключённым
  UAC ([GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)).
  14 GB диска — риск для Rust `target/` + `node_modules` + кешей, стоит учитывать.
- GitHub Actions кеширование: `actions/setup-node` с `cache: 'npm'` умеет кешировать npm;
  `actions/cache@v4` использует ключ/`restore-keys`, лимит по умолчанию 10 GB на репозиторий,
  неиспользуемые кеши удаляются через 7 дней; кеши не подписываются, не хранить в них секреты
  ([Dependency caching](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)).
- Официальный пример Tauri
  ([GitHub pipeline](https://v2.tauri.app/distribute/pipelines/github/)):
  `actions/checkout@v7`, `actions/setup-node@v6` с `cache: 'npm'` (или pnpm/yarn),
  `dtolnay/rust-toolchain@stable`, `Swatinem/rust-cache@v2` с `workspaces: './src-tauri -> target'`,
  `npm install`, затем `tauri-apps/tauri-action@v1` с `GITHUB_TOKEN` и `tagName`/`releaseName`/
  `releaseDraft`/`args`. Для создания/обновления релиза нужен `permissions: contents: write`.
  В README `tauri-action` пример использует `actions/checkout@v4` и `actions/setup-node@v4` —
  версии action'ов в документации расходятся, выбирать/проверять при реализации.
- `tauri-action` умеет:
  - собирать без загрузки в релиз (не указывать `tagName`, `releaseName`, `releaseId`), например
    с `uploadWorkflowArtifacts: true` для артефактов workflow;
  - загружать в существующий/новый GitHub Release (`releaseId` или `tagName`);
  - `releaseAssetNamePattern` для имён ассетов;
  - `uploadUpdaterJson`/`uploadUpdaterSignatures` — для будущего updater;
  - `args` для передачи флагов `tauri build` ([README](https://github.com/tauri-apps/tauri-action)).

Варианты пайплайна (кандидаты, не решения):

1. **PR-проверка на `windows-latest` без релиза**:
   `actions/checkout` → `actions/setup-node` (Node из `engines`, `cache: npm`) →
   `dtolnay/rust-toolchain@stable` (при необходимости `components: rustfmt, clippy`) →
   `Swatinem/rust-cache@v2` (`workspaces: src-tauri -> target`) → `npm ci` →
   `npm run check` (включая Rust-проверки) → `npm run tauri build -- --no-bundle` или полный
   `tauri build` → при необходимости `actions/upload-artifact`.
2. **Сборка/релиз через `tauri-action@v1`**:
   job на `windows-latest` с `permissions: contents: write`, `GITHUB_TOKEN`, `tagName`/`releaseName`
   и `releaseDraft: true` (или без них + `uploadWorkflowArtifacts: true` для сборки без релиза).
   Для таргета только NSIS — кандидат `args: "--bundles nsis"` или `bundle.targets: ["nsis"]`.
3. **Отдельный E2E-job на `windows-latest`**:
   по CI-гайду Tauri: установка `msedgedriver-tool` (для прямого `tauri-driver`) либо
   `@wdio/tauri-service` с `embedded`-провайдером (внешний драйвер не нужен), `cargo test` до
   WebDriver, затем сборка приложения и запуск WebdriverIO-тестов. Требует решения, добавлять ли
   E2E в PR или только в отдельный/ночной workflow.

## 8. Что учесть для будущих подписи и обновления (сейчас Out of scope)

Факты, чтобы не заложить несовместимые основы:

### Подпись Windows

- [Windows Code Signing](https://v2.tauri.app/distribute/sign/windows/):
  - Подпись нужна для Microsoft Store и против предупреждения SmartScreen; на Windows 11 с
    включённым Smart App Control неизвестные неподписанные приложения блокируются.
  - Вариант с OV-сертификатом: `bundle.windows.certificateThumbprint`, `digestAlgorithm`
    (рекомендуется `sha256`), `timestampUrl`; сертификат импортируется в хранилище Windows,
    `signtool` запускается bundler'ом.
  - Для GitHub Actions — секреты `WINDOWS_CERTIFICATE` (base64 `.pfx`) и
    `WINDOWS_CERTIFICATE_PASSWORD`; в документации приведён шаг импорта через `certutil`/
    `Import-PfxCertificate`; секреты GitHub Actions не хранить в кешах
    ([Secrets](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets)).
  - Альтернативы: `bundle.windows.signCommand` — Azure Key Vault через `relic`, Azure Artifact
    Signing (ранее Azure Trusted Signing) через `artifact-signing-cli`, либо любой кастомный
    инструмент подписи; для кросс-компиляции с Linux/macOS кастомный `signCommand` обязателен.
  - EV-сертификаты с 2024 года не дают мгновенной репутации SmartScreen; репутация набирается
    подписью последовательных релизов.
- Учитывать заранее: стабильные `identifier`/`productName`/`version`, выбор `installMode`
  (обновление per-user/per-machine), место в конфиге под `bundle.windows` signing-поля.

### Обновления (updater)

- [Updater plugin](https://v2.tauri.app/plugin/updater/):
  - Плагин `tauri-plugin-updater` (crates.io/npm), по документации требует Rust ≥ 1.94;
    в `capabilities` нужно разрешение `updater:default` (или точечные `updater:allow-*`).
  - Подпись обновлений обязательна, отключить нельзя: ключи генерируются `tauri signer generate`;
    приватный ключ — через env `TAURI_SIGNING_PRIVATE_KEY` (и опционально
    `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`); `.env`-файлы не работают.
  - `bundle.createUpdaterArtifacts: true`; на Windows рядом с `*-setup.exe` и `.msi` создаются
    `.sig`; в конфиге плагина `pubkey` и `endpoints` (HTTPS обязателен в production).
  - Статический JSON или динамический сервер; переменные `{{current_version}}`, `{{target}}`,
    `{{arch}}`; `tauri-action` умеет генерировать `latest.json` для GitHub Releases.
  - `installMode` на Windows: `passive` (по умолчанию, окно с прогрессом без действий
    пользователя), `basicUi`, `quiet` (не может сам запросить админа — только user-wide установка
    или запуск с правами админа).
  - На Windows приложение автоматически завершается при установке обновления (ограничение
    установщика Windows); есть хук `on_before_exit`.
  - Для updater-бандла NSIS всегда используется `downloadBootstrapper` (см. 4.4), т.е. выбор
    `offlineInstaller` для основного установщика не отменяет требования интернета для обновлений.
- Учитывать заранее: формат версии (SemVer), стабильность `identifier` и `productName`,
  `allowDowngrades` (по умолчанию `true`), подпись кода и подпись updater-артефактов — разные
  ключи/механизмы.

## 9. Кандидаты для grilling-решения

Без финальных решений; вопросы сформулированы для обсуждения:

1. **Таргеты Windows**: только NSIS (`bundle.targets: ["nsis"]`) или MSI + NSIS (`"all"`, с
   зависимостью от VBSCRIPT и WiX на Windows)?
2. **Имя NSIS-артефакта**: оставить дефолт Tauri `SystemDeck_{version}_x64-setup.exe`, или
   повторять схему `${productName}-${version}-setup.exe` через кастомный шаблон/переименование
   (или `releaseAssetNamePattern` в `tauri-action`)?
3. **Ярлыки/деинсталляция**: нужно ли сохранять `createDesktopShortcut: always` и как:
   `NSIS_HOOK_PREFINISHPAGE`, кастомный шаблон или дефолтный чекбокс установщика?
4. **WebView2**: оставить дефолтный `downloadBootstrapper` (маленький установщик, нужен интернет),
   или `embedBootstrapper` (~1.8 MB, лучше Windows 7), или `offlineInstaller` (~127 MB)?
   Нужна ли минимальная версия `minimumWebview2Version`?
5. **Режим установки NSIS**: `currentUser` (дефолт, без админа, `%LOCALAPPDATA%`) vs `perMachine`
   vs `both`; как это связано с будущими обновлениями и правами?
6. **Vite для renderer**: отдельный `vite.config.ts` под renderer vs адаптация текущего
   `electron.vite.config.ts`; какие npm-скрипты сохранить (`dev`, `build`, `build:win`, `smoke`)?
7. **Rust-проверки в `check`**: включать `fmt`/`clippy`/`test` в общий `npm run check` или
   вынести в `check:rust`/CI; какой способ warnings-as-errors (`-D warnings` vs
   `CARGO_BUILD_WARNINGS=deny`); нужен ли `--locked`; какие компоненты требовать от разработчика.
8. **Smoke-стратегия**: собственный env-probe харнесс (паритет с текущим `smoke-electron.mjs`),
   официальный WebdriverIO + `@wdio/tauri-service`, или оба (быстрый probe + E2E)? Где хранить
   результат, если stdout GUI-процесса на Windows окажется ненадёжным?
9. **CI**: PR-job только `check` + компиляция без бандла, или полноценная сборка NSIS на PR;
   использовать `tauri-action@v1` или обычные npm-скрипты; нужен ли отдельный/ночной E2E-job;
   политика кеширования Rust при лимите 14 GB диска раннера.
10. **Иконки**: генерировать `src-tauri/icons` через `tauri icon` один раз и коммитить, или
    генерировать в пайплайне; какой исходник (текущий `resources/icon.png` — проверить
    квадратность/прозрачность).
11. **Версионирование**: `version` в `tauri.conf.json` как единственный источник или ссылка на
    `package.json`; что считать источником истины при миграции.
12. **Будущие signing/updater**: какие поля закладывать сразу (`identifier`, `installMode`,
    `allowDowngrades`, `createUpdaterArtifacts`), а что оставить на отдельный тикет.

## 10. Открытые вопросы и непроверенное

- **Не измерено**: размер `.exe`/NSIS-инсталлятора и время сборки SystemDeck на Tauri; сравнение
  с Electron; время первого `tauri dev`. Нет установленного Rust-тулчейна (`cargo`/`rustc` не
  найдены), установка запрещена.
- **Не проверено на Windows**: вывод `tauri build --bundles nsis` (в CLI reference на странице
  Linux возможные значения `--bundles` перечислены неполно); фактическое имя/содержимое
  установщика; поведение ярлыков и `createDesktopShortcut`; работа silent/passive-флагов
  установщика; сборка MSI и наличие VBSCRIPT на конкретной машине/раннере.
- **Не проверено экспериментально**: захват stdout из release-GUI-бинарника Tauri на Windows;
  выбор `embedded`-провайдера WebdriverIO vs прямого `tauri-driver`; совместимость версий
  `actions/checkout`, `actions/setup-node`, `dtolnay/rust-toolchain`, `swatinem/rust-cache`,
  `tauri-action` (в документации Tauri и README указаны разные мажоры).
- **Требует уточнения при реализации**: минимальная версия Rust/Tauri 2 для выбранного набора
  плагинов (в документации updater указано Rust ≥ 1.94; docs.rs показывает `tauri 2.13.1`);
  необходимость `tauri::test` feature `test` в dev-dependencies; совместимость `mockIPC` событий
  (частично с 2.7.0); политика `build.removeUnusedCommands` с dynamic ACL.
- **Зависимость от миграции**: структура `src-tauri` (Cargo workspace или один крейт),
  разделение Rust-ядра и Tauri-обвязки, IPC-контракты `shared/ipc` — в этом исследовании не
  проектировались; на них повлияют ответы по CI и тестированию.
- **Контекст репозитория**: `.github/workflows` сейчас нет, поэтому CI-варианты — с нуля;
  существующие `check-boundaries.mjs` и `check-file-size.mjs` завязаны на JS/TS-структуру и
  остаются частью `npm run check` независимо от Tauri.

## 11. Источники

Официальная документация Tauri 2:

- [Create a Project](https://v2.tauri.app/start/create-project/)
- [Prerequisites](https://v2.tauri.app/start/prerequisites/)
- [Develop](https://v2.tauri.app/develop/)
- [Configuration reference](https://v2.tauri.app/reference/config/)
- [CLI reference](https://v2.tauri.app/reference/cli/)
- [App Icons](https://v2.tauri.app/develop/icons/)
- [App Size](https://v2.tauri.app/concept/size/)
- [Windows Installer](https://v2.tauri.app/distribute/windows-installer/)
- [Tests](https://v2.tauri.app/develop/tests/)
- [Mock Tauri APIs](https://v2.tauri.app/develop/tests/mocking/)
- [WebDriver](https://v2.tauri.app/develop/tests/webdriver/)
- [WebDriver manual setup](https://v2.tauri.app/develop/tests/webdriver/manual-setup/)
- [WebDriver CI](https://v2.tauri.app/develop/tests/webdriver/ci/)
- [GitHub pipeline](https://v2.tauri.app/distribute/pipelines/github/)
- [Windows Code Signing](https://v2.tauri.app/distribute/sign/windows/)
- [Updater plugin](https://v2.tauri.app/plugin/updater/)

Исходники Tauri / docs.rs:

- [docs.rs `tauri::test`](https://docs.rs/tauri/latest/tauri/test/index.html)
- [`tauri-bundler` NSIS `mod.rs`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/mod.rs)
- [`tauri-bundler` `installer.nsi`](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi)
- [tauri-action README](https://github.com/tauri-apps/tauri-action)

Rust / Cargo / GitHub Actions:

- [cargo-test](https://doc.rust-lang.org/cargo/commands/cargo-test.html)
- [cargo-fmt](https://doc.rust-lang.org/cargo/commands/cargo-fmt.html)
- [rustfmt README](https://github.com/rust-lang/rustfmt)
- [cargo-fmt source](https://github.com/rust-lang/rustfmt/blob/master/src/cargo-fmt/main.rs)
- [Clippy usage](https://doc.rust-lang.org/clippy/usage.html)
- [GitHub-hosted runners](https://docs.github.com/en/actions/reference/runners/github-hosted-runners)
- [Dependency caching](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching)
- [Using secrets in GitHub Actions](https://docs.github.com/en/actions/how-tos/write-workflows/choose-what-workflows-do/use-secrets)
