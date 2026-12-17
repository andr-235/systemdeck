---
goal: 'Минимальный Tauri 2 + Rust + React прототип для проверки спорных мест Tauri и Windows-API (#85)'
version: 1.0
date_created: 2026-12-17
last_updated: 2026-12-17
owner: systemdeck-agent
status: 'Completed'
tags: [prototype, migration, architecture, tauri, rust, windows]
---

# Introduction

![Status: Completed](https://img.shields.io/badge/status-Completed-brightgreen)

Одноразовый прототип для тикета #85 карты #72: подтверждает или опровергает фактами шесть спорных мест перед срезом 1. Финальные решения не принимаются; артефакт живёт в ветке `prototype/tauri-windows-spike`.

## 1. Requirements & Constraints

- **REQ-001**: Прототип на Tauri 2 + Rust + React; записывает JSON-отчёт по всем шести вопросам тикета #85 в файл и показывает его в UI.
- **REQ-002**: Проверить формат reject при ошибке десериализации аргументов/неизвестной команде и фактический origin WebView2 на Windows (dev и embedded).
- **REQ-003**: Проверить сигналы скрытия/показа/минимизации окна (`WindowEvent`, `visibilityState`, focus/blur, тики таймера).
- **REQ-004**: Замерить доставку Live Snapshot через `emit_to` и `Channel` (n=200, ~2 КБ) на реальном WebView2.
- **REQ-005**: Сравнить `FileType::is_symlink()` и `FILE_ATTRIBUTE_REPARSE_POINT` на junction/symlink/AppExecLink/cloud placeholder (если есть).
- **REQ-006**: Проверить PDH с английскими счётчиками на ru-RU Windows, счётчики CPU и wildcard Network/GPU, `GetSystemFirmwareTable` и `CommandLine` без elevation; зафиксировать число логических CPU (проверка >64 возможна только на машине с >64 CPU).
- **REQ-007**: Проверить `SHQueryRecycleBinW`/`SHEmptyRecycleBinW` из фонового потока и HRESULT на пустой корзине; корзина на машине пуста, существующие данные не удаляются.
- **CON-001**: Одноразовый код: тесты и полировка не нужны; артефакт не попадает в main.
- **SEC-001**: Секреты не логируются; destructive-операции (очистка корзины) выполняются только при подтверждённо пустой корзине.

## 2. Implementation Steps

### Implementation Phase 1

- GOAL-001: Собрать минимальное Tauri 2 + React приложение и Rust-пробы

| Task | Description | Completed | Date |
|------|-------------|-----------|------|
| TASK-001 | Создать `prototype/tauri-windows-spike/` (Vite + React + Tauri 2) и Rust-модуль проб Windows-API. | ✅ | 2026-12-17 |
| TASK-002 | Реализовать JS-пробы (origin, reject, events vs Channel, window visibility) и сохранение отчёта. | ✅ | 2026-12-17 |
| TASK-003 | Собрать и запустить прототип, зафиксировать отчёт (`REPORT.md`, `report.json`). | ✅ | 2026-12-17 |

## 3. Alternatives

- **ALT-001**: Отдельные консольные Rust-бинарники без Tauri — не проверяют WebView2 origin/reject/events/visibility, поэтому отклонено.

## 4. Dependencies

- **DEP-001**: Rust 1.100.1, VS Build Tools 2022, WebView2 Runtime, Node.js 24, npm-реестр и crates.io.

## 5. Files

- **FILE-001**: `prototype/tauri-windows-spike/**` — прототип-приложение и отчёт.

## 6. Testing

- **TEST-001**: Однократный запуск `npm run probe`; критерий — `report.json` заполнен по всем шести пунктам без паники.

## 7. Risks & Assumptions

- **RISK-001**: На машине 8 логических CPU (<64) — поведение PDH при >64 CPU не проверяется, фиксируется как непроверенное.
- **RISK-002**: Создание symlink без admin/developer mode может быть недоступно; фиксируется ошибка и тестируются доступные reparse points.
- **ASSUMPTION-001**: Запуск GUI-окна WebView2 возможен в текущей сессии Windows.

## 8. Related Specifications / Further Reading

- Issue #85: https://github.com/andr-235/systemdeck/issues/85
- Карта #72: https://github.com/andr-235/systemdeck/issues/72
