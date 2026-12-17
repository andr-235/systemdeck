# Отчёт прототипа #85: Tauri и Windows-API (факты для grilling)

Одноразовый прототип (ветка `prototype/tauri-windows-spike`, в main не мержится).
Окружение: Windows 11 Pro build 26200, ru-RU (LANGID 0x0419, ACP 1251),
WebView2/Edge 159, 8 логических CPU, пользователь без прав администратора,
Tauri 2.13.1, `windows` 0.62, debug-сборка (`cargo build`).

Запуск: `cd prototype/tauri-windows-spike && npm install && npm run probe`
(пишет `report.json` рядом; сырой вывод последнего прогона — `report.json`).

## 1. Origin и reject

- Фактический origin встроенного (production) WebView2 на Windows:
  `http://tauri.localhost` (`location.origin` и `window.url()` совпадают).
- Все rejections из `invoke` — **плоские строки** (`typeof === 'string'`,
  не `Error`, нет `message`/`code`):
  - неизвестная команда: `Command definitely_unknown_command_xyz not found`;
  - ошибка десериализации: ``invalid args `count` for command `probe_args`: invalid type: string "not-a-number", expected u32``;
  - отсутствующий аргумент: ``invalid args `count` for command `probe_args`: command probe_args missing required key count``;
  - `Err(String)` из команды: строка как есть (`boom`).
- Следствие для адаптера: любой reject надо оборачивать в `IpcResult`
  (`INTERNAL`) по факту строки, а не по полям `Error`.

## 2. Скрытие/показ окна

- `WindowEvent` не даёт событий на `hide()`/`show()` — в логе нет ни одного
  события между вызовами.
- `minimize()` даёт `Resized`, `Moved`, `Focused(false)`; `unminimize()` —
  `Moved`, `Resized`, `Focused(true)` (плюс короткий флап `Focused(false)`/`Focused(true)`).
- В WebView2 `document.visibilityState` остаётся `visible` даже при minimize и
  hide; события `visibilitychange` не приходят. `blur`/`focus` приходят только
  на minimize/unminimize, не на hide/show.
- 50-мс `setInterval` не троттлится: 66 тиков за 3317 мс, интервалы ~50 мс на
  всём протяжении (включая hide).
- Следствие: пауза `LiveScheduler` по hide/show возможна только через
  обёртку собственных команд скрытия/показа (или poll `is_visible()`), не через
  `WindowEvent`/`visibilityState`.

## 3. Events vs Channel (Live Snapshot)

200 сообщений по ~2 КБ (pad 2048), 3 раунда, debug-сборка; оба канала
доставили все сообщения, порядок сохранён:

| Раунд | events total, мс | channel total, мс | rust_send events/channel, мс |
|-------|------------------|-------------------|------------------------------|
| 1     | 81.8             | 78.9              | 78 / 75                      |
| 2     | 97.7             | 85.3              | 95 / 82                      |
| 3     | 85.9             | 79.9              | 83 / 74                      |

Средний gap ~0.37–0.48 мс, p95 ~0.6–0.7 мс, max ≤1.4 мс у обоих. На 1 с/снапшот
(~1–2 КБ) разница в пределах шума; `Channel` стабильно на ~3–12% быстрее.
Абсолютные числа — debug-сборка.

## 4. Reparse points: `is_symlink()` vs `FILE_ATTRIBUTE_REPARSE_POINT`

| Объект | Атрибуты | REPARSE_POINT | `is_symlink()` |
|--------|----------|---------------|----------------|
| junction (`mklink /J`) | 0x410 | да | **да** (при этом `is_dir() == false`) |
| `C:\Users\All Users` (junction) | 0x2416 | да | **да** |
| AppExecLink (`WindowsApps\*.exe`) | 0x420 | да | **нет** (`is_file() == true`) |
| hardlink / обычный файл | 0x20 | нет | нет |

- Создать symlink без admin/developer mode не удалось (`os error 1314`);
  symlink не проверен напрямую.
- Cloud placeholders (OneDrive) на машине отсутствуют — не проверены.
- Следствие: для «любой reparse point — лист» нужен именно
  `file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT`; `is_symlink()` пропускает
  AppExecLink и не отличает junction от каталога.

## 5. PDH, >64 CPU, Firmware, CommandLine

- **PDH на ru-RU Windows**: `PdhAddEnglishCounterW(\Processor(_Total)\% Idle Time)`
  → S_OK, значение 80.1%; `PdhAddCounterW` с тем же английским путём →
  `0xC0000BB8` (объект не найден); локализованный путь `\Процессор(_Total)\% загруженности`
  через `PdhAddCounterW` → `0xC0000BB9` (неверное локальное имя).
- `PdhAddEnglishCounterW` с wildcard `\GPU Engine(*)\Utilization Percentage` и
  `\Network Interface(*)\Bytes Received/sec` → S_OK.
- `PdhExpandWildCardPathW` с английскими путями: GPU Engine — 153 экземпляра
  (S_OK, имена вида `...\GPU Engine(pid_..._luid_..._eng_...)\Utilization Percentage`);
  Processor и Network Interface — `0xC0000BB8` (объект не найден: имена объектов
  локализованы). То есть expand не language-neutral; если он нужен — локальные
  пути на языке ОС, либо обходиться `PdhAddEnglishCounterW` + array-чтением.
- **>64 CPU не проверено**: на машине 8 логических CPU
  (`GetSystemInfo` = 8, `GetActiveProcessorCount(ALL_PROCESSOR_GROUPS)` = 8).
- **`GetSystemFirmwareTable('RSMB')` без elevation** — успех: 4374 байта,
  первые байты `00 03 02 00 ...` (SMBIOS 3.2).
- **`CommandLine` без elevation** через `NtQueryInformationProcess(60)`
  (`ProcessCommandLineInformation`) — успех для себя (322 байта) и
  `explorer.exe` (64 байта, `C:\Windows\Explorer.EXE`); первый вызов с пустым
  буфером возвращает `0xC0000004` (STATUS_INFO_LENGTH_MISMATCH) и требуемый размер.

## 6. Корзина (`SHQueryRecycleBinW` / `SHEmptyRecycleBinW`)

- Корзина на машине была пуста (0 элементов, 0 байт); `SHQueryRecycleBinW` →
  S_OK (`0x00000000`).
- `SHQueryRecycleBinW` с `Z:\` → `0x80004005` (E_FAIL, не `E_INVALIDARG`).
- `SHEmptyRecycleBinW` на **пустой** корзине → `0x8000FFFF` (E_UNEXPECTED) и
  из свежего фонового потока без COM-инициализации, и из фонового STA-потока
  (`CoInitializeEx` → S_OK). То есть на пустой корзине успех не приходит;
  `S_OK` ожидается только при реальной очистке (не проверяли — корзина пуста).
- Следствие: `0x8000FFFF` на пустой корзине нужно трактовать как «очищать
  нечего», а не как ошибку; STA для самого вызова `SHEmptyRecycleBinW` не
  обязателен (результат одинаковый).

## Не проверено / ограничения

- >64 логических CPU; symlink без elevation; cloud placeholders (OneDrive);
  непустая корзина и `S_OK` от `SHEmptyRecycleBinW`; dev-origin (`devUrl`)
  проверен бы только с запущенным Vite.
