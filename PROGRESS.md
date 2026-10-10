# PROGRESS — читать первым после компакта

Проект: родительский контроль для Windows (см. `CLAUDE.md` — рамка и архитектура).
Работаем ТОЛЬКО в `D:\projects\_claude\claude-windows-blocker`.

## Состояние на 2026-10-10

### ГОТОВО и проверено (вживую, в безопасном режиме, петля целиком)
- **Rust-агент** (`agent/`, target `x86_64-pc-windows-gnu`) — собирается, запускается.
  - Главный цикл: опрос сервера → применение пушей конфига → решение lock/unlock → heartbeat.
  - Решение: `force_unlock` / таймер `unlock_until` / `force_lock` / иначе расписание.
  - **Безопасный режим `--safe`**: реальную стену НЕ поднимает, пишет `WOULD LOCK/UNLOCK`. Весь тест шёл так.
  - **Расписание** работает локально (офлайн): пустое окно → LOCKED без всякого сервера.
  - **Аварийное комбо `Ctrl+Alt+Shift+End`**, файл-выключатель `C:\BLOCKER_UNLOCK`, авто-таймер `--max-lock N` — заложены в `lock.rs`.
- **Сервер-пульт** (`server/`, чистый Node, без зависимостей) — в Docker, слушает `:8300`.
  - REST: `GET /directive`, `POST /heartbeat` (токен устройства); `lock|unlock|clear|schedule|message|password|emergency-code|status|register` (admin-токен).
  - **MCP-сервер** (`server/src/mcp.js`) — тулзы `unlock_computer / lock_computer / back_to_schedule / set_schedule / set_message / set_password / set_emergency_code / get_status`. Нужен `npm install` (SDK).
- **Docker**: `server/docker-compose.yml`, образ `parental-control-server:local`, контейнер `pc-blocker-server` на `:8300`, том `./data`.
- **Петля доказана**: команда на сервер (роль облака/MCP) → агент опросил → переключился. Проверены lock / unlock(1h) / back_to_schedule и блокировка по расписанию.
- **Блокировка сайтов/программ** (`agent/src/block.rs`, метка `site-block-v1`): сайты через hosts
  (управляемый блок между маркерами, apex+www, `ipconfig /flushdns`); программы — перечисление
  процессов (CreateToolhelp32Snapshot) + TerminateProcess по имени exe. Пушится `set_blocklist`
  (сервер `blocklist`, MCP-тулза). В safe-режиме НЕ трогает hosts и НЕ убивает — только
  `WOULD BLOCK / WOULD KILL`. Проверено вживую (youtube/tiktok + blocker.exe).
  Примечание: предотвращение ЗАПУСКА программ — пока poll-and-kill (каждый опрос), не драйвер/IFEO.

### Как воспроизвести демо (безопасно, без реальной блокировки)
```
cd server && docker compose up -d --build         # сервер на :8300
# агент (debug) уже собран: agent/target/debug/blocker.exe
# рядом лежит agent/target/debug/blocker-config.json (poll 2s, config_version 999)
blocker.exe --safe                                 # НИКОГДА не поднимает стену
# команды пультом:
curl -s -X POST http://127.0.0.1:8300/api/v1/device/child-pc-1/lock   -H "Authorization: Bearer admin-token"
curl -s -X POST http://127.0.0.1:8300/api/v1/device/child-pc-1/unlock -H "Authorization: Bearer admin-token" -H "Content-Type: application/json" -d "{\"hours\":1}"
curl -s -X POST http://127.0.0.1:8300/api/v1/device/child-pc-1/clear  -H "Authorization: Bearer admin-token"
```

## Среда / грабли (важно)
- Rust НЕ в PATH: `C:/Users/sofro/rust/bin`. Плюс для сборки нужен dlltool из
  `C:/Users/sofro/rust/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained` в PATH.
- В системе НЕТ `as.exe` (GNU-ассемблер) → крейты на `windows-sys`/raw-dylib (chrono `clock`,
  native-tls/schannel) НЕ собираются. Поэтому: время через `winapi GetLocalTime`, HTTP-only `ureq`.
- Сборку крейтов/докер гонять, когда брандмауэр не режет сеть (была блокировка; Ross разлочил).
  Docker Desktop после простоя надо поднимать и ждать ~1–2 мин готовности движка.
- Вывод агента при редиректе в файл буферизуется — поэтому `lock::logln()` c flush.

## TODO / следующие фазы
1. **Реальная стена** (не safe): визуально проверить на ВМ/с предохранителями, НЕ на рабочей машине Ross.
2. **Ввод пароля/аварийного кода на самой стене** (сейчас `check_emergency` не задействован — dead_code warning). Скрытый вызов окна + проверка пароля/кода локально (офлайн-разблокировка).
3. **Стойкость**: Windows-служба SYSTEM + watchdog, автозапуск в HKLM, политика Диспетчера задач. Ребёнок = стандартный пользователь.
4. **HTTPS для прод**: сейчас агент HTTP-only. Варианты: системный `curl.exe` для polling, либо доустановить binutils (`as.exe`) и вернуть native-tls, либо перейти на MSVC-тулчейн. Описать в DEPLOY.md.
5. ~~Блокировка сайтов/программ~~ — ГОТОВО (safe-режим), метка `site-block-v1`. Осталось: обкатать
   РЕАЛЬНОЕ применение hosts (нужен запуск агента elevated/служба) и, при желании, IFEO для запрета запуска.
6. **`DEPLOY.md`**: есть (VPS, HTTPS, сборка, установка, MCP). Дополнить разделом про blocklist при надобности.
7. Release-сборка `.exe` (сейчас только debug).
