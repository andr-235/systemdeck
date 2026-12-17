# Источники Windows-метрик Rust-ядра — `windows` 0.62 + `wmi` 0.18, без `sysinfo` и PowerShell

Миграция SystemDeck с Electron на Tauri 2 + Rust-ядро (#72) требует паритета текущих источников метрик (ADR 0009) без вызова PowerShell на каждом тике. Исследование #74 показало, что все источники достижимы нативно или через WMI/PDH в процессе. Решили: базовый слой — `windows` 0.62.x (единая версия с зависимостью `wmi`) и `wmi` 0.18.x, `sysinfo` не используем; PowerShell из метрик убираем полностью; сохраняем строгий паритет с Electron по контракту, формулам, `Unavailable`-семантике и каденсу. Отклонения допустимы только точечно и с явным обоснованием.

## Decision

- **CPU Snapshot**: сырые тики `NtQuerySystemInformation(SystemProcessorPerformanceInformation)`, маппинг полей по формуле libuv (как текущий `os.cpus()`), допущение «до 64 логических CPU» документируется.
- **CPU Info**: модель/номинал частоты — `ProcessorNameString`/`~MHz` из реестра `HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0`; `physicalCores` — `GetLogicalProcessorInformationEx(RelationProcessorCore)`, ошибка → `null`.
- **Memory**: RAM — `GlobalMemoryStatusEx`; swap — та же формула, что у `Win32_OperatingSystem`, перенесённая на `GetPerformanceInfo`: `total = PageSize × (CommitLimit − PhysicalTotal)`, `used = PageSize × (CommitTotal + PhysicalAvailable − PhysicalTotal)`, `total <= 0` или `used < 0` → `null`. Формула покрывается юнит-тестами.
- **Disk Volume**: `GetLogicalDriveStringsW` + `GetDriveTypeW(DRIVE_FIXED)` + `GetVolumeInformationW` + `GetDiskFreeSpaceExW`; свободно — `lpTotalNumberOfFreeBytes` (не `lpFreeBytesAvailableToCaller`); пустая метка/ФС → `null`, нет размера → пропуск тома, ошибка → `[]`.
- **Network Interface**: постоянный PDH-query в `windows` (`PdhOpenQueryW` + `PdhAddEnglishCounterW` для `\Network Interface(*)\Bytes Received/sec` и `Bytes Sent/sec`), те же инстансы и фильтр `rx <= 0 && tx <= 0`; прогрев query двойным `PdhCollectQueryData` при создании, чтобы первый отрисованный тик имел rates; нет данных/счётчика → `[]`.
- **GPU Adapter**: `wmi::Win32_VideoController` (`Name`, `AdapterCompatibility`, `AdapterRAM`, `DriverVersion`, `sharedMemoryBytes: null`), кэш на всё время работы; потолок `AdapterRAM` ~4 ГБ сохраняется как паритет.
- **GPU Utilization**: тот же PDH-счётчик `\GPU Engine(*)\Utilization Percentage`, regex `luid_(0x…)_(0x…)_phys_0`, **максимум** по LUID, сортировка LUID; warmup `null` на первом тике; нет данных/ошибка → `[{ utilization: null }]`; ошибка не роняет тик.
- **Temperature**: `wmi` (`ROOT\WMI`, `MSAcpi_ThermalZoneTemperature`), `round((tenthsKelvin − 2732) / 10)`, eager-probe один раз при старте с кэшем, ошибка/отказ доступа → `[]`; права администратора не запрашиваются.
- **Process Snapshot**: `wmi::Win32_Process` со всеми текущими полями; дельта CPU% считается в Rust-ядре (первый read → `null`), `protected` — по списку имён, ошибка → `{ processes: [] }`, чтение раз в 5 с. Нативный гибрид Toolhelp/`OpenProcess` — кандидат на оптимизацию после замеров прототипа #85. Срез Processes (#101/#102) исправляет первопричину #71: формула нормализуется на число логических процессоров (0–100% общей мощности), System Idle Process (PID 0) исключается, новый процесс и повторное использование PID без совпадения `CreationDate` получают `cpuPercent: null`; отклонение от паритета Electron зафиксировано в ADR 0012.
- **System Information**: три WMI-класса через `wmi` (`Win32_OperatingSystem`, `Win32_ComputerSystem`, `Win32_BaseBoard`) для строкового паритета + нативные `hostname` (`GetComputerNameExW`), `uptimeSeconds` (`GetTickCount64`), `arch`; кэш; ошибка возвращается как `IpcResult::Err`.
- **Unavailable и ошибки**: сохраняются 1:1 по каждому источнику (см. исследование #74, §3); унификация — отдельное продуктовое решение, не часть переноса.
- **Каденс и кеширование**: без изменений — live-тик 500–5000 мс (по умолчанию 1000), без наложения тактов; процессы раз в 5 с; статика (CPU Info, GPU Adapter, System Info, Temperature) кэшируется на время жизни процесса.
- **Потоки и таймауты**: два выделенных блокирующих `std::thread`-воркера — WMI-воркер (владеет `WMIConnection`, COM на потоке) и live-воркер (владеет постоянными PDH-query сети/GPU); async-планировщик Tauri отдаёт задачи и ждёт с таймаутом 5 с, по таймауту возвращает `Unavailable`-значение и пишет в Application Log. Зависший COM-вызов не отменяется и блокирует только свой воркер; health-check/пересоздание воркера — вне этого решения.

## Considered Options

- **`windows` 0.101 + дублирование версий в lockfile**: отклонено — `wmi` 0.18 тянет `windows` 0.59–0.62; две версии крупного крейта ухудшают время сборки и размер без выигрыша для используемых стабильных Win32 API.
- **`sysinfo` как фасад**: отклонено — не даёт паритета по CPU Snapshot (нет разбивки user/sys/idle/irq), GPU Utilization (sum по LUID вместо max), Temperature (один сенсор `"Computer"`), Process Snapshot (нет user/kernel, `threadCount`, `protected`); другая семантика swap (`CommitTotal − PhysicalTotal`); тянет `windows` 0.62.x.
- **`windows-sys` вместо `windows`**: отклонено — нет typed PDH/COM-биндингов, потребовался бы смешанный слой ради небольшого выигрыша в компиляции.
- **PowerShell fallback при отказе нативного источника**: отклонено — возвращает порождение процессов на тиках, зависимость от локализации/таймаутов и основную проблему, ради которой идёт миграция.
- **Унификация `Unavailable` и ошибок всех источников**: отклонено — ломает существующие контракты `Shared` и ожидания UI; отдельное продуктовое решение.
- **DXGI для GPU Adapter**: отклонено — нет `DriverVersion` и строки `AdapterCompatibility`, другой набор адаптеров; точная 64-битная память и `SharedSystemMemory` — отклонение от паритета.
- **`GetIfTable2` для сети**: отклонено — другой набор интерфейсов (loopback/виртуальные/VPN) и имена `Alias` вместо PDH `InstanceName`.
- **Нативный гибрид Toolhelp для процессов**: отложен — быстрее WMI, но больше кода и edge cases (`CommandLine`, защищённые процессы, переиспользование PID); вернуться, если замеры #85 покажут узкое место WMI на 5-секундном цикле.
- **Реестр/SMBIOS для System Information**: отклонено — требует маппинга строк (`ProductName` на Windows 11, формат `Version`/`Caption`), риск отличий от WMI-паритета при разовом вызове.
- **`spawn_blocking` на каждый вызов**: отклонено — COM/PDH-состояние привязано к потоку, пересоздание query/соединения на каждый вызов дороже выделенного воркера.
- **Один общий воркер на WMI и PDH**: отклонено — тяжёлый WMI-запрос процессов может задержать live-тик.

## Consequences

- Зависимости Rust-ядра: `windows = "0.62"` с точечными feature-флагами + `wmi = "0.18"`; одна версия `windows` в `Cargo.lock`. Пересмотр версии — только при необходимости API новее 0.62.
- В `src-tauri` появляются два блокирующих воркера; команды/планировщик ждут их результаты асинхронно с таймаутом 5 с. `WMIConnection` не покидает WMI-поток.
- Формулы CPU-тиков (маппинг libuv) и swap переносятся в чистые функции с юнит-тестами; поведение PDH на русскоязычной Windows (имена инстансов, `PDH_NO_DATA` на первом сэмпле) и маппинг полей CPU проверяются в прототипе #85.
- Точные списки `Unavailable`-значений по источникам остаются контрактом `src/shared`; отказ WMI/PDH не роняет тик и не порождает PowerShell-процесс.
- Права: все источники, кроме Temperature, работают без администратора; Temperature при отказе доступа даёт `[]`, как в Electron.
- Обновление `docs/architecture.md` и `CONTEXT.md` под Tauri+Rust остаётся в тикете #83 со ссылкой на этот ADR.
