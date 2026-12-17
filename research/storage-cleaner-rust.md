# Исследование: перенос Storage Scan и Cleaner на Rust (Tauri 2)

Тикет: #75 (wayfinder:research), часть карты #72. Цель — собрать факты для решения о переносе
`src/main/storage/**` и `src/main/cleaner/**` на Rust-ядро Tauri 2 с паритетом на Windows.
Инварианты — [ADR 0013](../docs/adr/0013-storage-scan-protocol.md) и
[ADR 0017](../docs/adr/0017-cleaner-safety-model.md), термины — [CONTEXT.md](../CONTEXT.md).

Документ фиксирует факты, риски и варианты; финальных решений не принимает.

## 1. Что делает текущий код (границы паритета)

Факты по исходникам worktree:

- **Scan** (`src/main/storage/scan.ts`, `ScanManager.ts`): рекурсивный read-only обход корня
  фиксированного тома (`C:\`), один активный Scan на сессию, кэш `Map<volumeId, ScanResult>` в
  памяти. В каталоге `readdir(path, { withFileTypes: true })`; записи-ссылки
  (`isSymbolicLink()`) исключаются из обхода и не считаются ни файлами, ни каталогами; каталоги
  обходятся после файлов, дочерние каталоги сортируются по имени (`localeCompare`), затем
  `children` сортируются по убыванию `sizeBytes`. Ошибка `readdir` каталога превращает узел в
  `inaccessible: true` (размер 0, файлов 0) и продолжает обход. Ошибка `stat` файла — файл
  пропускается. `stat` файлов идёт чанками по 16 (`Promise.all`). Проверка отмены — перед
  каталогом, перед чанком `stat` и перед каждым подкаталогом. Прогресс — на каждый чанк и
  недоступный каталог; троттлинг 100 мс в `ScanManager` (`performance.now()`). Терминальное
  событие `complete | cancelled | failed`; `complete` несёт весь `ScanResult`.
- **Категории** (`src/main/storage/fileTypes.ts`): хардкод-таблица расширений (ASCII-ключи,
  нижний регистр) на 9 категорий; `lastIndexOf('.')`, `.` и имена без точки — `Other`.
- **Largest Files** (`src/main/util/topK.ts`, `scan.ts`): `BoundedTopK` — min-heap на 100
  элементов, замена только при строго большем размере; `snapshot()` сортирует по убыванию
  размера (сопутствующий порядок при равных размерах — порядок обхода/сортировки JS stable).
- **Cleaner** (`src/main/cleaner/**`): allow-правила по категориям (`user-temp`, `windows-temp`,
  `recycle-bin`, `thumbnail-cache`, `browser-cache`, `log-files`), protected paths побеждают allow
  (`%WINDIR%\{System32,SysWOW64,WinSxS,Boot}` + точный путь активного Application Log).
  Preview строит кандидатов обходом только allow-корней (ссылки не обходятся), с порогом возраста
  (`TEMP`/`LOG` — 24 ч) и статусами источников `ok | partial | empty | unavailable`. Одна активная
  preview-сессия с TTL 5 минут; Renderer при удалении передаёт только `sessionId` + ID кандидатов,
  без путей. Перед удалением правила пересобираются заново (включая обнаружение кэшей браузеров).
- **Удаление файлов** (`deleter.ts`): **текущая реализация удаляет выбранные файлы постоянно**
  через `fs.unlink` (не в корзину): повторная проверка правила/protected, `lstat` (размер, `mtimeMs`,
  не symlink, `isFile`), сверка с preview; `EBUSY` → `skipped/CLEAN_FILE_IN_USE`, прочие ошибки →
  `failed`. Ошибка `lstat`/несовпадение параметров → `skipped/CLEAN_ENTRY_INVALID`.
- **Корзина** (`recycleShell.ts`, `recycleBin.ts`): только категория `recycle-bin` работает через
  Shell: список fixed-томов — PowerShell `Get-CimInstance Win32_LogicalDisk -Filter 'DriveType=3'`;
  замер тома — PowerShell + встроенный C# P/Invoke `SHQueryRecycleBin`; очистка —
  `Clear-RecycleBin -DriveLetter '<L>' -Force -ErrorAction Stop` с таймаутом 120 с; до/после
  замеряются `SHQueryRecycleBin`, `bytesFreed = max(0, before - after)`; занятая/неподтверждённая
  очистка даёт `CLEAN_SHELL_UNAVAILABLE`/`CLEAN_SIZE_UNVERIFIED`.
- **Preview/report** (`preview.ts`, `previewSession.ts`, `report.ts`, `progress.ts`,
  `CleanerManager.ts`): per-item отчёт `deleted | skipped | failed`, сводка из items; прогресс
  running троттлится 100 мс, терминальное событие отправляется всегда; отмена идемпотентна по
  `operationId` и проверяется между кандидатами; если обработано меньше `total` — статус
  `cancelled`.

## 2. Обход тома: Rust-примитивы и отличия от Node

### 2.1. `std::fs::read_dir` + `DirEntry`

- На Windows `read_dir` использует `FindFirstFileExW` с `FindExInfoBasic` (не заполняет
  `cAlternateFileName`); записи несут `WIN32_FIND_DATAW`, поэтому `DirEntry::file_type()` и
  `DirEntry::metadata()` на Windows не требуют дополнительных системных вызовов
  ([std::fs::DirEntry](https://doc.rust-lang.org/std/fs/struct.DirEntry.html), исходник
  [library/std/src/sys/fs/windows.rs](https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/fs/windows.rs)).
  Это потенциально дешевле текущей схемы `readdir` + `stat` на каждый файл (размер
  `WIN32_FIND_DATAW` уже содержит `nFileSizeHigh/Low`); `DirEntry::metadata().file_size()`/`len()`
  даёт размер без открытия файла. Для `mtime` в Cleaner (сверка preview) нужен `last_write_time`
  из `MetadataExt` (FILETIME, 100 нс) либо `modified()`.
- `MetadataExt::file_attributes()` стабилен и отдаёт `dwFileAttributes` (включая
  `FILE_ATTRIBUTE_REPARSE_POINT`); `file_attributes` есть в
  [MetadataExt](https://doc.rust-lang.org/std/os/windows/fs/trait.MetadataExt.html).
- Ошибки чтения каталога — `std::io::Error` с `raw_os_error()` (например `5` =
  `ERROR_ACCESS_DENIED`); `ReadDir` — итератор `Result`, то есть ошибка может прийти и на
  отдельной записи, а не только при открытии каталога. Текущий Node `readdir` либо отдаёт весь
  список, либо отклоняет промис целиком — поведение при частичной ошибке итерации надо
  зафиксировать явно.
- `std::fs::read_dir` на Windows использует verbatim-пути (`maybe_verbatim`) для длинных путей;
  `PathBuf::from`/`canonicalize` могут давать префикс `\\?\`, который не везде принимают shell и
  UI-контракты. Для нормализации отображения/путей к Shell есть крейт
  [`dunce`](https://docs.rs/dunce/latest/dunce/) (`simplified`, `canonicalize`, сохраняющий
  `\\?\` только когда без него путь не выразить).

### 2.2. Reparse Point: важное расхождение семантики Node и Rust std

- В Node/libuv `readdir`/`scandir` на Windows помечает **любой** объект с
  `FILE_ATTRIBUTE_REPARSE_POINT` как `UV__DT_LINK` (см.
  [libuv `fs__scandir`](https://raw.githubusercontent.com/libuv/libuv/v1.x/src/win/fs.c)), поэтому
  текущий `entry.isSymbolicLink()` в TS отсекает все reparse points, включая, например, cloud
  placeholders/OneDrive и WOF-сжатые файлы.
- Rust std `FileType::is_symlink()` на Windows истинно только для reparse point с установленным
  name-surrogate битом (`0x20000000`): символические ссылки и junction/mount point; прочие теги
  считаются обычными файлами/каталогами
  ([исходник std](https://raw.githubusercontent.com/rust-lang/rust/master/library/std/src/sys/fs/windows.rs),
  [Reparse Point Tags](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-point-tags),
  [File Attribute Constants](https://learn.microsoft.com/en-us/windows/win32/fileio/file-attribute-constants)).
  То есть простое `is_symlink()` в Rust **не даёт** паритета с текущим TS для всех reparse points.
- Если инвариант «Reparse Point никогда не обходится» трактовать как «любой reparse point — лист»,
  в Rust нужно проверять сырой `FILE_ATTRIBUTE_REPARSE_POINT` (через `MetadataExt::file_attributes`
  или `windows` crate / `WIN32_FIND_DATAW`), а не только `FileType::is_symlink()`.
  Для уточнения политики может понадобиться и тег (`IO_REPARSE_TAG_SYMLINK`,
  `IO_REPARSE_TAG_MOUNT_POINT`, cloud/WOF/AppExecLink и т.д. — список в
  [Reparse Point Tags](https://learn.microsoft.com/en-us/windows/win32/fileio/reparse-point-tags)).
- `Path::is_dir()`/`Path::is_file()` следуют по ссылке и для обхода опасны: проверять тип нужно по
  `DirEntry::file_type()`/`symlink_metadata()` (аналог `lstat`), иначе junction-каталог может быть
  обойдён.
- В `Cleaner` walker и обнаружение браузерных профилей сейчас отбрасывают `entry.isSymbolicLink()`
  до `stat`; для паритета нужен тот же явный критерий reparse point, иначе Rust начнёт
  рассматривать cloud-каталоги/файлы как обычные (и может вызвать recall данных при обходе).

### 2.3. `walkdir` как готовый обходчик

[`walkdir` 3.1.1](https://docs.rs/walkdir/latest/walkdir/struct.WalkDir.html):

- По умолчанию `follow_links(false)`, ошибки отдаются элементами итератора и не прерывают обход.
- **Важно:** `follow_root_links(true)` включён по умолчанию — корневая ссылка обходится, если явно
  не выключить; для инварианта «корень фиксированного тома, ссылки не обходим» это надо помнить.
- Есть `sort_by`/`sort_by_key`/`sort_by_file_name`, `contents_first`, `max_open`,
  `same_file_system` (поддерживается на Windows).
- Для Scan нужен собственный рекурсивный проход ради `DirectoryNode` (агрегаты `sizeBytes`,
  `filesBytes`, `fileCount`, `inaccessible`), порядка обхода и единого состояния; `walkdir`
  удобнее как кандидат для Cleaner walker (плоский обход allow-корней с отбрасыванием ошибок), но
  и там надо решить, как получать `inaccessible`/`unavailableRoots` и сортировку. Параллельный
  аналог — `jwalk` (не проверялся в этом исследовании) или собственный обход + `rayon`.

### 2.4. Параллелизм и производительность

- В Rust на Windows размер файла доступен из `DirEntry::metadata()` без syscall, поэтому
  необходимость в чанках `stat` по 16 отпадает; остаётся I/O на чтение каталогов. Параллелить
  можно обход подкаталогов (например, `rayon::iter::ParallelIterator` —
  [docs.rs](https://docs.rs/rayon/latest/rayon/iter/trait.ParallelIterator.html)) или оставить
  последовательный обход; при параллелизме состояние (дерево, heap, typeTotals, счётчики)
  нужно либо агрегировать per-thread и сводить, либо закрыть `Mutex`/атомиками с осторожностью к
  производительности. Текущий TS-скан последователен по каталогам, так что параллелизм — не
  обязательство паритета, а оптимизация-кандидат.
- Память: `DirectoryNode` дерево на системном диске может быть большим (сотни тысяч узлов);
  Rust-структуры с `String`/`PathBuf`/`Vec` на узел и сериализация в JSON — основной расход,
  сравнимый с текущим Main-кэшем. Lean-результат и top-100 уже ограничивают хранение файлов.

### 2.5. Inaccessible Directory и ошибки

- Текущая политика: любая ошибка `readdir` → узел `inaccessible: true`, `sizeBytes/filesBytes/
  fileCount = 0`, `scannedEntries++`, прогресс, обход продолжается; счётчик
  `inaccessibleDirectories` в итоге. В Rust это `read_dir` error (и, при желании, ошибки
  итератора) → тот же узел. Для Cleaner: ошибка чтения allow-корня → `unavailableRoots`
  (с кодом ошибки), ошибка вложенного каталога → `inaccessibleDirs`; статус источника
  `partial`/`unavailable` различается (issue #56/#58).
- Маппинг кодов: Node `EACCES/EPERM/ENOENT/ENOTDIR` для сообщений в `sourceStatus.ts`; в Rust
  `raw_os_error` даёт Win32-коды (`5`, `2`, `3`, `267` и т.п.) — функцию `accessReason` нужно
  переписать под `io::ErrorKind`/raw OS error, иначе тексты статусов изменятся. libuv переводит
  `ERROR_ACCESS_DENIED`/`ERROR_PRIVILEGE_NOT_HELD` в `UV_EPERM`, `ERROR_FILE_NOT_FOUND` и др. в
  `UV_ENOENT` ([libuv `uv_translate_sys_error`](https://raw.githubusercontent.com/libuv/libuv/v1.x/src/win/error.c)).

## 3. Largest Files: heap на 100

- Rust `std::collections::BinaryHeap` — max-heap; для ограниченного top-K используется
  `BinaryHeap<Reverse<Entry>>` (min-heap по ключу) или эквивалент: при `len == K` сравнивать с
  корнем и заменять (`peek_mut`/`pop`+`push`), сложность O(log K) на вставку
  ([BinaryHeap](https://doc.rust-lang.org/std/collections/struct.BinaryHeap.html)).
- Ключ: `sizeBytes: u64` (не `f64`), чтобы не было потери точности; для детерминированного
  порядка при равных размерах нужен tie-breaker (например, путь или порядковый номер обнаружения),
  потому что `BinaryHeap` не гарантирует порядок равных элементов, а текущий `BoundedTopK`
  сохраняет порядок добавления и сортирует stable-сортировкой. Вариант с полной сортировкой
  только на финальном снапшоте (K=100) дешёв.
- Текущий `snapshot()` возвращает элементы только из heap; при равных размерах на границе K
  выбор зависит от порядка обхода. В Rust при параллельном обходе порядок обхода станет
  недетерминированным, поэтому tie-break (или последовательный сбор) стоит зафиксировать в
  тестах.

## 4. File Type Category

- Контракт `FileTypeCategory` — строковый union в Shared; в Rust это `enum` с
  `#[serde(rename_all = ...)]` под существующие строки (`Documents`, `Images`, ...), таблица
  расширений — статическая `match`/`phf`-подобная функция или `HashMap` (таблица небольшая,
  хардкод в Main/ядре сохраняет ADR-прецедент).
- Тонкости паритета с `classifyFileTypeCategory`:
  - TS берёт `name.trim()`, `lastIndexOf('.')`, `extension.toLowerCase()`; Rust
    `Path::extension()` имеет другую семантику для имён вида `foo.`, `.gitignore`, `..`, имён с
    несколькими точками и не-UTF-16. Безопаснее повторить алгоритм по `OsStr`/`to_string_lossy`
    либо явно зафиксировать отличия (Windows-имена в WTF-16 могут содержать непарные суррогаты,
    `to_str()` вернёт `None`; текущий Node хранит строки JS, где такие имена уже прошли через
    UTF-8/WTF-8 конверсию).
  - Для таблицы ключей ASCII допустим `to_ascii_lowercase`; Unicode-регистр в расширениях
    таблицы не участвует.
- Категория для `LargestFileEntry` и `FileTypeTotal` считается в том же проходе; сумма
  `typeTotals` должна совпадать с `scannedBytes` так же, как сейчас.

## 5. Отмена, прогресс и модель потоков Tauri 2

- **Модель выполнения Tauri:** async-команды выполняются в отдельной async-задаче через
  `async_runtime::spawn`; синхронные команды без `async` — на главном потоке (если не указано
  `#[tauri::command(async)]`). Тяжёлые Scan/Cleaner нельзя запускать на главном потоке; варианты:
  `async fn` + `tauri::async_runtime::spawn_blocking` (или собственный `std::thread`) для
  файловых операций, либо команда помечена `(async)` и внутри `spawn_blocking`
  ([Tauri: Calling Rust from the Frontend](https://tauri.app/develop/calling-rust/)).
- **Отмена:** для синхронного/блокирующего обхода достаточно `Arc<AtomicBool>`
  (`Ordering::Relaxed`/`Acquire`) с проверками в тех же точках, что сейчас (каталог, чанк/запись,
  подкаталог; для Cleaner — между кандидатами). В async/кооперативном коде — крейт
  [`tokio_util::sync::CancellationToken`](https://docs.rs/tokio-util/latest/tokio_util/sync/struct.CancellationToken.html)
  (`cancel`, `is_cancelled`, `cancelled().await`, `child_token`); он полезен, если параллельные
  задачи/каналы должны завершаться вместе, но для одного фонового потока `AtomicBool` проще.
  `rayon` поддерживает ранний выход через `try_for_each`/флаг в замыкании (проверять флаг в
  каждой задаче).
- **Прогресс:** throttle 100 мс по `std::time::Instant` (аналог `performance.now()`), отправка
  running-событий best-effort (ошибка отправки не должна ронять операцию), терминальное событие
  всегда. В Tauri события (`Emitter::emit`, `emit_to`) — асинхронные, без типа, только JSON;
  для высокочастотного потока документация рекомендует `tauri::ipc::Channel`
  ([Tauri: Calling Rust from the Frontend](https://tauri.app/develop/calling-rust/), [Events](https://tauri.app/develop/calling-rust/#event-system)).
- **Риск размера терминального события:** сейчас `complete` несёт весь `ScanResult` (дерево
  каталогов тома) в push-событии. В Tauri это JSON-сериализация всего дерева в событие/канал;
  альтернатива — терминальное событие без `result` + `storage:scan:get` (кэш уже есть в Main).
  Это изменение протокола/контракта, кандидат на grilling.
- **Состояние:** `ScanManager` (один активный скан, кэш по тому) и `CleanerManager` (одна
  активная операция + резерв `starting`, preview-сессия, `operationId`) переносятся в
  `tauri::State<Mutex<...>>` или актор-поток с каналом команд. Нужно не держать `Mutex` через
  `await`/длительную блокирующую работу и корректно обрабатывать poisoned lock; ошибки
  активной операции (`SCAN_ALREADY_ACTIVE`, `SCAN_NOT_ACTIVE`, `CLEAN_*`) остаются кодами IPC
  Error (в Tauri — `Result<T, E>` с `Serialize`-ошибкой `{ code, message }`, без stack/cause).

## 6. Удаление файлов: постоянное удаление и его риски

- **Паритет с текущим TS:** `std::fs::symlink_metadata` (аналог `lstat`: не следует по ссылке,
  отдаёт size/mtime/тип), проверка `file_type().is_file()`/не-ссылка, сверка размера и mtime,
  затем `std::fs::remove_file`. Документация: на Windows `remove_file` использует `DeleteFile`,
  а для read-only файлов — `CreateFileW` + `SetFileInformationByHandle`
  ([std::fs::remove_file](https://doc.rust-lang.org/std/fs/fn.remove_file.html)); в исходнике
  std при `ERROR_ACCESS_DENIED` пробуется POSIX-delete с
  `FILE_DISPOSITION_IGNORE_READONLY_ATTRIBUTE` (то же делает libuv в `fs__unlink_rmdir`).
- **Коды ошибок и `CLEAN_FILE_IN_USE`:** libuv переводит `ERROR_SHARING_VIOLATION (32)` и
  `ERROR_LOCK_VIOLATION (33)` в `UV_EBUSY`, а `ERROR_ACCESS_DENIED (5)` — в `UV_EPERM`
  ([libuv error.c](https://raw.githubusercontent.com/libuv/libuv/v1.x/src/win/error.c)). В Rust
  `io::Error::raw_os_error()` даёт те же Win32-коды: для паритета `EBUSY` → `CLEAN_FILE_IN_USE`
  нужно маппить 32/33 (и отдельно решить, что делать с 5: `failed` как сейчас). Занятый
  thumbcache/файл Explorer'ом — ожидаемый пропуск, не ошибка операции.
- **`mtime` в контракте:** Node `lstat().mtimeMs` — float миллисекунд (производная от FILETIME
  100 нс). В Rust `last_write_time()` — `u64` FILETIME (100 нс с 1601); при переносе нужно
  выбрать единицу и округление (например, JS-совместимые миллисекунды, целое `i64`/`f64`) и
  использовать одну функцию в preview и delete, иначе сверка «файл изменился после preview» будет
  ложно срабатывать.
- **TOCTOU / подмена пути:** текущая проверка allow/protected и `lstat` лексические, затем
  `unlink` по пути. Если между проверкой и удалением родительский каталог подменён junction'ом,
  путь может указать на файл вне allow-корня (та же экспозиция есть и в текущем TS). Кандидаты
  усиления: проверка компонентов на reparse point, открытие handle с
  `FILE_FLAG_OPEN_REPARSE_POINT` + `GetFinalPathNameByHandleW`/`CreateFileW` и удаление по
  handle через `SetFileInformationByHandle` (`FILE_DISPOSITION_INFO_EX`), либо принятие текущего
  риска как осознанного (требует решения; API:
  [GetFinalPathNameByHandleW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getfinalpathnamebyhandlew),
  [GetFileInformationByHandleEx](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-getfileinformationbyhandleex)).
  `std::fs::remove_file` handle-семантику наружу не отдаёт; для неё нужен `windows` crate.
- **Важно для продуктового решения:** перенос как есть сохраняет **постоянное** удаление файлов
  кандидатов, а не перемещение в корзину. Если требование «безопасное удаление через корзину»
  относится и к произвольным файлам Cleaner (а не только к категории `recycle-bin`), это меняет
  поведение и требует отдельного решения (см. раздел 7.4).

## 7. Корзина и Shell API

### 7.1. Текущая PowerShell-граница

`recycleShell.ts` использует три операции: перечень fixed-томов (WMI/CIM), замер корзины тома
(`SHQueryRecycleBin` через `Add-Type` C#) и очистку (`Clear-RecycleBin -DriveLetter ...`).
Все три имеют прямые Win32-аналоги, поэтому строгой необходимости в PowerShell для них нет.

### 7.2. `SHQueryRecycleBinW` и `SHEmptyRecycleBinW`

- [`SHQueryRecycleBinW`](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shqueryrecyclebinw):
  `HRESULT SHQueryRecycleBinW(LPCWSTR pszRootPath, LPSHQUERYRBINFO pSHQueryRBInfo)`, структура
  `SHQUERYRBINFO { cbSize, i64Size, i64NumItems }`; `cbSize` обязателен; в Windows 2000+ `NULL`
  в `pszRootPath` даёт `E_INVALIDARG` (раньше — все корзины). Возвращает `S_OK`/HRESULT.
  В Rust — прямой FFI через `windows` crate; перед вызовом выставлять `cbSize`, проверять
  `HRESULT == S_OK` и неотрицательные `size/items` (как `measured()` в TS).
- [`SHEmptyRecycleBinW`](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shemptyrecyclebinw):
  `HRESULT SHEmptyRecycleBinW(HWND hwnd, LPCWSTR pszRootPath, DWORD dwFlags)`, флаги
  `SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND`. `pszRootPath = NULL/""` очищает
  **все** корзины на всех дисках — передавать только явный корень тома (`C:\`), никогда `NULL`.
  Возвращает HRESULT.
- **Как устроен `Clear-RecycleBin`:** исходник PowerShell
  [`ClearRecycleBinCommand.cs`](https://raw.githubusercontent.com/PowerShell/PowerShell/master/src/Microsoft.PowerShell.Commands.Management/commands/management/ClearRecycleBinCommand.cs)
  проверяет, что `DriveInfo.DriveType == Fixed`, и вызывает
  `SHEmptyRecycleBin(IntPtr.Zero, drivePath, SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI |
  SHERB_NOSOUND)` — то есть Rust-вызов `SHEmptyRecycleBinW` с теми же флагами
  воспроизводит механизм cmdlet'а. В исходнике PowerShell возвращаемый `uint` **не проверяется**,
  с комментарием, что ошибка возвращается только если корзина уже пуста (это поведение не
  описано в документации Learn — факт из исходника, требует проверки на целевых Windows).
  Текущий TS дополнительно измеряет корзину до/после через `SHQueryRecycleBin`, поэтому при
  переносе надо решить: проверять ли HRESULT `SHEmptyRecycleBinW` (и как трактовать «уже пусто»)
  или сохранить модель «замер до/после + ошибка только при отказе/неподтверждении».
- **Ограничения/риски Shell-очистки:** поведение `SHEmptyRecycleBinW` зависит от оболочки
  (Explorer/Shell), текущей пользовательской сессии и версии Windows; документация не
  гарантирует поток/COM-квартиру для этих функций; при вызове из фонового потока Tauri нужно
  проверить на практике (возможна необходимость STA/инициализации Shell, как у `IFileOperation`).
  Флаги подавляют UI; без них возможны диалоги/звук. Очистка корзины другого пользователя или
  системных томов может требовать прав.

### 7.3. Список fixed-томов без PowerShell/WMI

- [`GetLogicalDrives`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getlogicaldrives)
  возвращает битовую маску назначенных букв (бит 0 = A, ...).
- [`GetDriveTypeW`](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdrivetypew)
  для `"C:\\"` (обязательный завершающий `\`) возвращает `DRIVE_FIXED = 3` (и др.:
  `DRIVE_REMOVABLE=2`, `DRIVE_REMOTE=4`, `DRIVE_CDROM=5`, `DRIVE_RAMDISK=6`). Это соответствует
  фильтру WMI `Win32_LogicalDisk.DriveType=3`, который использует текущий TS. Оба вызова есть в
  `windows` crate (`Win32::Storage::FileSystem`), PowerShell не нужен.

### 7.4. Перемещение файлов в корзину (если это понадобится для файлов Cleaner)

Сейчас этот сценарий в TS отсутствует, но вопрос тикета упоминает корзину через
Shell API/`IFileOperation`/`SHFileOperation`:

- [`IFileOperation`](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileoperation)
  — COM-интерфейс (Vista+), замена `SHFileOperation`; **работает только в STA** («can only be
  applied in a single-threaded apartment (STA)... For MTA, you still must use SHFileOperation»).
  Для элементов — `IShellItem` (`SHCreateItemFromParsingName`), `DeleteItem`/`DeleteItems`,
  `PerformOperations`, `GetAnyOperationsAborted`, `SetOperationFlags`;
  [`SetOperationFlags`](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags):
  по умолчанию `FOF_ALLOWUNDO | FOF_NOCONFIRMMKDIR`; `FOFX_RECYCLEONDELETE` (0x00080000, Win8+)
  — «When a file is deleted, send it to the Recycle Bin rather than permanently deleting it»;
  `FOF_ALLOWUNDO` — сохранять undo; `FOF_NOCONFIRMATION`, `FOF_NOERRORUI`, `FOF_SILENT`;
  `FOFX_EARLYFAILURE` (только вместе с `FOF_NOERRORUI`); `FOF_WANTNUKEWARNING` — предупреждать о
  безвозвратном удалении; `FOFX_NOSKIPJUNCTIONS` — заходить в Shell namespace junctions (по
  умолчанию не заходят). `Advise`/`Unadvise` подключают sink для статуса/ошибок по элементам;
  `GetAnyOperationsAborted` нужно проверять, потому что Shell может вернуть успех при
  пропущенных/прерванных операциях (см. комментарии в `perform_operations` крейта `trash`).
- **Подводный камень `DeleteItem`:** по разбору в исходнике `trash`
  ([docs.rs source windows.rs](https://docs.rs/crate/trash/latest/source/src/windows.rs))
  `IFileOperation::DeleteItem` **удаляет безвозвратно**, если элемент нельзя положить в корзину
  (например, сетевой ресурс без корзины, слишком большой файл); `FOF_WANTNUKEWARNING` может
  показать модальный диалог, не подавляемый `FOF_NO_UI`, и заблокировать вызов; по утверждению
  автора, ни один флаг не заставляет операцию завершиться ошибкой вместо этого. Альтернатива из
  того же исходника — `ITransferSource::RecycleItem`: получить recycle bin как
  `SHGetKnownFolderItem(FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT)`, у элемента — parent
  (`IShellItem::GetParent`), `BindToHandler(BHID_Transfer)`, затем
  [`RecycleItem(item, recycle_bin, TSF_NORMAL)`](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-itransfersource-recycleitem);
  метод только перемещает в корзину и при невозможности оставляет элемент на месте с ошибкой.
- **`SHFileOperationW`** ([Learn](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shfileoperationw)):
  устаревший API, `SHFILEOPSTRUCT` с двойным `\0`-терминатором списка путей, `FOF_ALLOWUNDO`
  кладёт в корзину, без него удаляет навсегда; возвращает 0 и при отмене пользователем (нужно
  проверять `fAnyOperationsAborted`), коды ошибок частично «pre-Win32» и неточны; документация
  рекомендует `IFileOperation` с Vista. Может рассматриваться только как MTA-совместимый
  fallback, но он слабее по отчётности.
- **Крейт `trash` 5.4.2** ([docs.rs](https://docs.rs/trash/latest/trash/)): умеет Windows
  (корзина, `os_limited`: list/inspect/restore/purge), но **помечен как unmaintained**: «5.4.2 is
  the final planned release. No further fixes, including security fixes, are planned». Его код —
  полезный первоисточник по COM/windows-обвязке (инициализация COM через фичи
  `coinit_apartmentthreaded`/`coinit_multithreaded`, проверка «неоднозначных» путей: хвостовые
  точка/пробел, ADS `:stream`, DOS-устройства `CON`/`NUL` и т.п., нормализация verbatim-путей в
  ordinary parsing name), но зависимость от него — риск сопровождения; кандидат — собственная
  тонкая обёртка над `windows` crate или вендоринг, а не обязательное подключение крейта.

### 7.5. Что потребует PowerShell fallback

Фактических сценариев, где без PowerShell нельзя обойтись, в текущих операциях Cleaner не
видно: `SHQueryRecycleBinW`, `SHEmptyRecycleBinW`, `GetLogicalDrives`/`GetDriveTypeW` покрывают
корзину и список томов напрямую (`windows` crate). Кандидаты на fallback/обсуждение:

- если нужна точная воспроизводимость поведения `Clear-RecycleBin` на конкретной версии Windows
  (включая недокументированное поведение HRESULT при пустой корзине и локализованные ошибки);
- если выяснится, что `SHEmptyRecycleBinW`/Shell COM нельзя надёжно вызвать из фонового потока
  Tauri без STA/UI-потока;
- если остальная часть приложения сохраняет PowerShell-слой (`ps.ts`) для других подсистем и
  единый fallback дешевле отдельной Win32-обёртки;
- перемещение файлов в корзину через `IFileOperation`/`ITransferSource` PowerShell не требует,
  но имеет собственные риски (STA, диалоги, безвозвратное удаление при сбое recycle) и должно
  решаться отдельно от паритета.

## 8. Protected Paths и нормализация путей

- Текущий TS: `normalizeCleanerPath` заменяет `/` на `\`, срезает хвостовые `\`, приводит к
  нижнему регистру; `isPathStrictlyUnderRoot` — префикс с границей `\`; `isPathUnderRoot` —
  равенство или строго под корнем; `dedupeRoots` убирает точные дубли и вложенные корни.
  Protected: `%WINDIR%\{System32,SysWOW64,WinSxS,Boot}` (фолбэк `C:\Windows` при сломанном
  `%WINDIR%`/`%SystemRoot%`) и точный путь активного Application Log; deny проверяется раньше
  allow (`isDeletionAllowed`).
- В Rust:
  - `std::env::var_os("WINDIR")`/`"SystemRoot"`, `LOCALAPPDATA`, `APPDATA`, `TEMP`, `TMP` —
    значения окружения в `OsString` (не терять не-UTF-16); валидация `envDir` (абсолютный путь с
    буквой диска, запрет `.`/`..`, корня диска) переносится как чистая функция и остаётся
    тестируемой с инъекцией снимка env.
  - Сравнение путей: сейчас JS `toLowerCase()` (Unicode lowercase) + префикс строки. В Rust
    можно повторить Unicode-lowercase, но точнее семантика Windows — порядковое сравнение без
    учёта регистра через OS-таблицу:
    [`CompareStringOrdinal(..., TRUE)`](https://learn.microsoft.com/en-us/windows/win32/api/stringapiset/nf-stringapiset-comparestringordinal).
    Отличия могут проявиться на не-ASCII именах (`ß`, `İ`, кириллица и т.п.), а также на
    коротких 8.3-именах, хвостовых точках/пробелах, ADS (`file:stream`), смешанных `/`/`\`,
    verbatim-префиксе `\\?\` и `\\?\UNC\`. Для защит от обхода правил это не косметика, а
    граница безопасности — нужно явно выбрать модель нормализации (компоненты `Path` +
    регистронезависимое сравнение Windows) и тесты на эти случаи.
  - `std::fs::canonicalize`/`dunce::canonicalize` **не** подходят как основа для allow/protected
    проверок: canonicalize следует по reparse points (junction может «увести» путь за allow-корень
    или, наоборот, изменить результат), требует существования объекта и возвращает `\\?\`-пути.
    Проверки остаются лексическими (как сейчас), а handle-based финальная проверка — отдельный
    кандидат усиления (см. TOCTOU в разделе 6).
- **Путь Application Log меняется при переезде на Tauri:** Tauri
  [`PathResolver::app_log_dir()`](https://docs.rs/tauri/latest/tauri/path/struct.PathResolver.html)
  на Windows даёт `local_data_dir/<bundle_identifier>/logs` (или переопределяется
  `appDirectoriesOverride`), тогда как Electron `userData/logs` обычно лежит под
  `%APPDATA%/<app>`. Это влияет сразу на правило `log-files` (allow-root), на protected-путь
  активного лога и на UI. Нужно решить: закрепить путь логов Tauri через конфиг/совместимый
  каталог или принять новый путь и миграционное правило. Это кандидат для grilling.

## 9. TEMP, Windows Temp и browser cache roots

- Текущие правила (`rules.ts`, `tempRoots.ts`, `browserRoots.ts`):
  - `user-temp`: база `%LOCALAPPDATA%\Temp`; `%TEMP%`/`%TMP%` добавляются, только если
    нормализованный путь равен базе или строго под ней; иначе игнорируются; дубли/вложенность
    дедуплицируются.
  - `windows-temp`: `%WINDIR%\Temp` (или `%SystemRoot%\Temp`); паттерн
    `\.(tmp|temp|log|bak)$|^~/i`, возраст ≥ 24 ч.
  - `thumbnail-cache`: `%LOCALAPPDATA%\Microsoft\Windows\Explorer\thumbcache_*.db`.
  - `log-files`: ротированные `systemdeck.log.<N>` в каталоге логов, возраст ≥ 24 ч; активный
    `systemdeck.log` защищён.
  - `browser-cache`: Chrome/Edge — `%LOCALAPPDATA%\{Google\Chrome\Microsoft\Edge}\User Data`,
    Firefox — `%APPDATA%\Mozilla\Firefox\Profiles`; профиль подтверждается файлом
    `Preferences`/`prefs.js`, кэш — только точные подкаталоги `Cache`, `Code Cache`, `GPUCache`
    или `cache2`; ссылки-профили и ссылки-кэши пропускаются; отсутствие браузера — `empty`, отказ
    доступа — `unavailable`/`partial`.
- В Rust это чистые файловые операции без обязательных новых крейтов: пути строятся из
  env-снимка, обход — через `read_dir`/`symlink_metadata`/`metadata` (или `walkdir`), проверка
  подтверждающих файлов и каталогов — по `DirEntry::file_type()` (не `Path::is_dir()`, чтобы не
  сходить по ссылке). Дешёвый способ получить `mtimeMs` — `MetadataExt::last_write_time`
  (FILETIME) с переводом в единицы контракта.
- Альтернатива env — `tauri::path::PathResolver` (`local_data_dir`/`config_dir` — это
  `FOLDERID_LocalAppData`/`FOLDERID_RoamingAppData`). Она расходится с текущей семантикой
  «снимок переменных окружения» (и с инъекцией env в тестах); выбор между env-снимком и
  Known Folder API — кандидат для grilling (важно для тестов и для поведения при переопределённых
  переменных).

## 10. Preview-сессия, отчёт и ошибки

- Модель `PreviewSessionStore` (одна активная сессия, TTL 5 мин, ID кандидата = `sessionId:uuid`,
  новая сессия инвалидирует старую, `resolve` по ID) переносится в Rust без изменений логики;
  для ID подойдёт крейт `uuid` (v4) или собственный генератор, инжектируемый в тестах.
- `CleanerManager` держит `starting`-резерв до первого `await` в `startDelete`, чтобы preview не
  мог подменить выбор во время асинхронного обнаружения правил; в Rust аналог — синхронная
  установка флага/состояния под mutex до запуска фоновой задачи.
- `CleanupReport` — чистая функция от `Vec<CleanupItemResult>` (сводка `total/deleted/skipped/
  failed/freedBytes`), сериализуется `serde` в те же имена полей (`camelCase`); `bytesFreed`
  считается только по `deleted` (включая разницу замеров корзины), не по preview-оценке.
- Ошибки: сохранить контракт `{ code, message }` без `stack`/`cause`; в Rust — enum ошибок с
  `thiserror`/ручным `Serialize`, полный текст/HRESULT/`io::Error` — в Rust-лог (с сохранением
  Log Redaction по ключам `password|token|secret|key|auth|credential`). Для HRESULT удобно
  хранить `HRESULT` как `i32`/`u32` и форматировать hex (как `hr=0x...` в TS).
- **Тестируемость:** чтобы сохранить colocated-тесты и инъекцию fake-fs/fake-shell (PAT-001),
  ядро Scan/Cleaner стоит держать отдельным модулем/крейтом без зависимости от `tauri`,
  с trait-границами `ScanFs`/`CleanerFs`/`RecycleShell` (или чистыми функциями над абстракцией
  ФС), а Tauri-команды — тонким адаптером. В dev-зависимостях для тестов на реальной ФС полезен
  `tempfile`.

## 11. Крейты и API: сводка

| Область | Кандидаты | Первоисточники / примечания |
| --- | --- | --- |
| ФС, обход, удаление | `std::fs` (`read_dir`, `symlink_metadata`, `metadata`, `remove_file`), `std::os::windows::fs::MetadataExt` | [DirEntry](https://doc.rust-lang.org/std/fs/struct.DirEntry.html), [MetadataExt](https://doc.rust-lang.org/std/os/windows/fs/trait.MetadataExt.html), [remove_file](https://doc.rust-lang.org/std/fs/fn.remove_file.html) |
| Win32/COM | `windows` crate (`Win32::UI::Shell`, `Win32::Storage::FileSystem`, `Win32::System::Com`); при желании `windows-sys` для плоских вызовов | [IFileOperation](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nn-shobjidl_core-ifileoperation), [SetOperationFlags](https://learn.microsoft.com/en-us/windows/win32/api/shobjidl_core/nf-shobjidl_core-ifileoperation-setoperationflags), [SHQueryRecycleBinW](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shqueryrecyclebinw), [SHEmptyRecycleBinW](https://learn.microsoft.com/en-us/windows/win32/api/shellapi/nf-shellapi-shemptyrecyclebinw), [GetDriveTypeW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getdrivetypew), [GetLogicalDrives](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-getlogicaldrives) |
| Хождение по каталогам | `walkdir` 3.1.1 (опционально); `rayon` 1.12 (опционально для параллелизма) | [WalkDir](https://docs.rs/walkdir/latest/walkdir/struct.WalkDir.html), [ParallelIterator](https://docs.rs/rayon/latest/rayon/iter/trait.ParallelIterator.html) |
| Отмена/async | `std::sync::atomic::AtomicBool`, `std::thread`; `tokio` + `tokio-util` `CancellationToken`; `tauri::async_runtime::spawn_blocking` | [CancellationToken](https://docs.rs/tokio-util/latest/tokio_util/sync/struct.CancellationToken.html), [Tauri commands](https://tauri.app/develop/calling-rust/) |
| Корутины/контракты | `serde`/`serde_json`, `thiserror`, `uuid`; Tauri `Emitter`/`Channel`/`State` | [Tauri commands/events](https://tauri.app/develop/calling-rust/) |
| Пути/логи | `dunce` 1.0.5 (нормализация `\\?\`), Tauri `PathResolver` | [dunce](https://docs.rs/dunce/latest/dunce/), [PathResolver](https://docs.rs/tauri/latest/tauri/path/struct.PathResolver.html) |
| Корзина (готовый крейт) | `trash` 5.4.2 — только как источник/референс; **unmaintained** | [trash docs](https://docs.rs/trash/latest/trash/), [source windows.rs](https://docs.rs/crate/trash/latest/source/src/windows.rs) |
| Тесты | `tempfile` (dev), fake-fs/fake-shell traits по образцу текущих тестов | — |

## 12. Риски (сводка)

1. **Семантика reparse points:** Node отсекает все reparse points, Rust `is_symlink()` — только
   symlink/junction; без явной проверки `FILE_ATTRIBUTE_REPARSE_POINT` изменится поведение на
   OneDrive/cloud/WOF/AppExecLink и появится риск обхода/recall данных.
2. **TOCTOU при удалении по пути** (лексическая проверка → `unlink`): возможна подмена
   родителя на junction; текущий TS имеет ту же экспозицию, но перенос — повод решить, нужна ли
   handle-based защита.
3. **PowerShell-поведение `Clear-RecycleBin`:** HRESULT `SHEmptyRecycleBinW` при пустой корзине
   и точные ошибки не документированы (в исходнике PowerShell результат игнорируется); возможны
   отличия в текстах/кодах от текущего TS, который делает замер до/после.
4. **STA/COM и фоновая модель Tauri:** `IFileOperation` строго STA; для `SHEmptyRecycleBinW`/
   `SHQueryRecycleBinW` документация не фиксирует требования к квартире — нужна проверка на
   реальном Windows из фонового потока.
5. **`IFileOperation::DeleteItem` может удалить безвозвратно** при невозможности recycle
   (сеть, размер) и показать модальный диалог (`FOF_WANTNUKEWARNING`); `trash` crate unmaintained.
6. **Политика удаления:** сейчас файлы Cleaner удаляются постоянно (`unlink`); «корзина» в
   текущем коде — только агрегат категории `recycle-bin`. Смешение этих сценариев изменит
   продуктовое поведение и отчёт (`bytesFreed`, частичные неуспехи).
7. **Пути и регистр:** Unicode-регистр/lowercase, 8.3-имена, хвостовые точка/пробел, ADS,
   verbatim-префиксы, UNC, разные разделители — риск ложного allow/protected-вердикта; наивный
   `canonicalize` не подходит (следует по ссылкам).
8. **Смена пути логов при Tauri** (`app_log_dir` = `%LOCALAPPDATA%\<bundle_id>\logs` vs Electron
   `userData/logs`) ломает паритет правила `log-files` и protected-пути активного лога без
   миграционного решения.
9. **Точность `mtime` и размеров в IPC:** JS `mtimeMs` (float ms) vs FILETIME (100 нс); сверка
   preview/delete должна использовать одну единицу; `u64` байты в JSON — проверить сериализацию
   и JS-безопасные пределы.
10. **Объём терминального события:** `ScanResult` целиком в JSON-событии Tauri может быть
    тяжёлым (большое дерево каталогов) и блокировать/тормозить доставку; канал/`get` — кандидаты.
11. **Параллельный обход** (rayon) меняет порядок обнаружения, прогресс `currentPath` и
    tie-break top-100; нужно либо сохранять детерминизм, либо зафиксировать новые гарантии.
12. **Отсутствие проверки на реальной Windows в этом исследовании** (нет установленного Rust
    toolchain, код не собирался и не запускался): все выводы — по первичным источникам
    (Microsoft Learn, docs.rs, исходники Rust/libuv/PowerShell/trash).

## 13. Кандидаты для grilling-решений (без финальных выводов)

1. Модель выполнения и IPC: один/несколько blocking-потоков + `State<Mutex>` или async-задачи
   Tokio; глобальные `emit`-события vs `Channel`; передавать ли `ScanResult` в терминальном
   событии или только по `storage:scan:get`.
2. Reparse Point: считать ли «не обходим» любой reparse point (паритет с libuv) или только
   symlink/junction (семантика std); как классифицировать cloud placeholders/OneDrive/WOF;
   где проверять — только в обходе или и в удалении.
3. Пути и безопасность: лексическая нормализация на компонентах + `CompareStringOrdinal` vs
   Unicode-lowercase; нужна ли handle-based защита от TOCTOU (`GetFinalPathNameByHandleW`,
   `FILE_DISPOSITION_INFO_EX`); поведение с verbatim-путями и `dunce`.
4. Удаление файлов: сохранить постоянное `remove_file` (паритет) или перейти на корзину
   (`IFileOperation`/`ITransferSource::RecycleItem`)? Если корзина — какой API, как получать
   per-item результат/отмену (sink) и что делать с элементами, которые нельзя recycle (ошибка vs
   permanent delete vs пропуск).
5. Корзина категории `recycle-bin`: `SHEmptyRecycleBinW` напрямую (как PowerShell) с замером
   до/после; проверять ли HRESULT; нужен ли PowerShell fallback для конкретных версий Windows
   или для ошибок; где выполнять Shell-вызовы (STA-поток/UI-поток).
6. Судьба `trash` crate: не подключать (unmaintained) / вендорить нужное / реализовать свой
   тонкий модуль; какие проверки «неоднозначных» путей из его опыта перенести.
7. `log-files` и Application Log: сохранить Electron-каталог через конфиг Tauri или принять
   новый `app_log_dir`; как защищать активный лог и ротации при смене пути.
8. TEMP/browser roots: оставаться на снимке env (тестируемость и текущая семантика) или
   переходить на `PathResolver`/Known Folders; как инжектировать окружение в тестах.
9. Производительность и детерминизм: последовательный обход vs `rayon`/`jwalk`; источник размера
   файла (`DirEntry::metadata` без syscall vs `stat`), tie-break top-100 и сортировка имён
   (`localeCompare` vs ordinal).
10. Тестовый стенд на Windows: junctions, symlink-файлы/каталоги, OneDrive/cloud placeholder,
    read-only и занятый файл (sharing violation 32), длинные пути, не-ASCII имена, пустая/непустая
    корзина, несколько fixed-томов; проверка `SHEmptyRecycleBinW` из фонового потока.

## 14. Что не проверялось

- Rust-код не собирался и не запускался (toolchain не устанавливался по условию задачи);
  поведение `std::fs`/Shell API на конкретной версии Windows не измерялось.
- Утверждение о «всех reparse points как ссылках» в Node/libuv выведено из исходника
  `fs__scandir` (v1.x ветка libuv) и не проверялось эмпирически на текущей версии Electron/Node
  проекта.
- Поведение `SHEmptyRecycleBinW` при пустой корзине и в фоновом потоке известно только по
  документации Learn и комментарию в исходнике PowerShell; на целевых сборках Windows не
  воспроизводилось.
- Не проверялась совместимость конкретных версий крейтов с текущим toolchain Tauri 2 (версии
  docs.rs указаны на дату исследования: Rust std docs 1.100.1, walkdir 3.1.1, rayon 1.12.0,
  tokio-util 0.7.20, dunce 1.0.5, trash 5.4.2, tauri 2.13.1).
