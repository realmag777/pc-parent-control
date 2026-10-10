# DEPLOY — развёртывание родительского контроля

Две части: **сервер-пульт** (на твоём VPS, поддомен + HTTPS) и **агент** (на ПК ребёнка).

> Статус: петля проверена в безопасном режиме. Перед боевой установкой остаются
> фазы из `PROGRESS.md` (реальная стена с предохранителями, ввод кода на стене,
> служба/автозапуск, HTTPS из агента). Этот файл — как разворачивать то, что есть,
> и куда вписывать твои значения.

---

## 1. Сервер на VPS

### 1.1. Запуск контейнера
На VPS (Docker + docker compose):
```bash
git clone <твой-репо> && cd claude-windows-blocker/server
# ВАЖНО: задать свой admin-токен (это ключ от пульта!)
export ADMIN_TOKEN="$(openssl rand -hex 24)"
docker compose up -d --build
# сервер слушает :8300 внутри; наружу его НЕ публикуем напрямую — только через HTTPS-прокси
```
Проверка: `curl http://127.0.0.1:8300/health` → `{"ok":true,...}`.

### 1.2. Поддомен + HTTPS (reverse proxy)
REST наружу только по HTTPS. Пример с **Caddy** (сам получает Let's Encrypt):
```
kids.example.com {
    reverse_proxy 127.0.0.1:8300
}
```
Или nginx + certbot — проксировать `https://kids.example.com` → `127.0.0.1:8300`.
В docker-compose порт можно не публиковать наружу (убрать `ports`), если прокси на том же хосте — тогда проксируй на имя контейнера/сеть.

### 1.3. Регистрация устройства ребёнка
Создать устройство и получить его токен:
```bash
curl -s -X POST https://kids.example.com/api/v1/device/child-pc-1/register \
  -H "Authorization: Bearer $ADMIN_TOKEN" \
  -H "Content-Type: application/json" -d '{}'
# -> {"ok":true,"device_id":"child-pc-1","token":"<DEVICE_TOKEN>"}
```
Запиши `DEVICE_TOKEN` — он пойдёт в конфиг агента. (По умолчанию уже засеяно `child-pc-1`/`test-token` — для прода смени через register или смени токен.)

### 1.4. Задать пароль, аварийный код, расписание
Через REST (или те же действия тулзами MCP, см. §3):
```bash
A="-H \"Authorization: Bearer $ADMIN_TOKEN\" -H \"Content-Type: application/json\""
# супер-пароль родителя
curl -s -X POST https://kids.example.com/api/v1/device/child-pc-1/password        -d '{"password":"<НОВЫЙ_ПАРОЛЬ>"}' ...
# аварийный офлайн-код
curl -s -X POST https://kids.example.com/api/v1/device/child-pc-1/emergency-code  -d '{"code":"<АВАР_КОД>"}' ...
# расписание: 7 дней (Пн..Вс), минуты от полуночи. Пример: будни 16:00-19:00, выходные 10:00-13:00 и 15:00-20:00
curl -s -X POST https://kids.example.com/api/v1/device/child-pc-1/schedule -d '{
  "schedule": {"days": [
    [{"start_min":960,"end_min":1140}],
    [{"start_min":960,"end_min":1140}],
    [{"start_min":960,"end_min":1140}],
    [{"start_min":960,"end_min":1140}],
    [{"start_min":960,"end_min":1140}],
    [{"start_min":600,"end_min":780},{"start_min":900,"end_min":1200}],
    [{"start_min":600,"end_min":780},{"start_min":900,"end_min":1200}]
  ]}
}' ...
```

---

## 2. Агент на ПК ребёнка

### 2.1. Сборка release `.exe` (на этой машине)
Rust не в PATH, и нужен dlltool из self-contained. Из git-bash:
```bash
export PATH="/c/Users/sofro/rust/bin:/c/Users/sofro/rust/lib/rustlib/x86_64-pc-windows-gnu/bin/self-contained:$PATH"
cd agent && cargo build --release
# -> agent/target/release/blocker.exe
```
Сеть до crates.io нужна только при первой сборке (следи, чтобы брандмауэр не резал).

### 2.2. Конфиг
Рядом с `blocker.exe` положить `blocker-config.json`:
```json
{
  "server_url": "https://kids.example.com",
  "device_id": "child-pc-1",
  "device_token": "<DEVICE_TOKEN из 1.3>",
  "poll_interval_secs": 30,
  "password_hash": "<sha256 пароля>",
  "emergency_code_hash": "<sha256 аварийного кода>",
  "schedule": { "days": [[],[],[],[],[],[],[]] },
  "config_version": 0
}
```
Пароль/код/расписание всё равно прилетят с сервера (и перезапишут локальные) при первом
опросе, где `config_version` сервера выше. Хэш sha256 можно получить:
`printf '%s' 'ТЕКСТ' | sha256sum`.

### 2.3. Установка и автозапуск
```bat
blocker.exe install      :: пишет конфиг-умолчание (если нет) и автозапуск (HKCU Run)
blocker.exe status       :: показать текущий конфиг
blocker.exe              :: запустить агент (боевой режим — поднимает реальную стену)
blocker.exe --safe       :: тест-режим: стену НЕ поднимает, только логи
blocker.exe uninstall <ПАРОЛЬ>   :: снять автозапуск (нужен супер-пароль)
```

### 2.4. ПРЕДОХРАНИТЕЛИ (пока идёт обкатка — не убирать)
- **`Ctrl+Alt+Shift+End`** — всегда снимает стену, снимает хук, закрывает агент. Офлайн, без пароля.
- **Файл `C:\BLOCKER_UNLOCK`** — если существует, агент разблокируется.
- **`blocker.exe --max-lock 60`** — стена сама снимется через 60 с (для тестов реальной стены).

---

## 3. MCP-пульт (управление агентом/Claude)

На машине, где живёт твой MCP-агент:
```bash
cd server && npm install            # ставит @modelcontextprotocol/sdk, zod
CONTROL_URL="https://kids.example.com" ADMIN_TOKEN="<твой admin>" node src/mcp.js
```
Зарегистрируй это как stdio-MCP-сервер у своего агента. Доступные тулзы:
`get_status`, `unlock_computer(device,hours)`, `lock_computer(device)`,
`back_to_schedule(device)`, `set_schedule(device,schedule)`, `set_message(device,message)`,
`set_password(device,password)`, `set_emergency_code(device,code)`,
`set_blocklist(device,sites,apps)` — точечная блокировка сайтов (hosts) и программ (по имени exe),
независимо от стены. REST-аналог: `POST /api/v1/device/<id>/blocklist {"sites":[...],"apps":[...]}`
(admin-токен). Реальное применение hosts требует запуска агента elevated/как служба.
Тогда с телефона через своего агента: «разблокируй child-pc-1 на час» и т.п.

---

## 4. Важно про надёжность и честные ограничения
- **Ребёнок должен быть СТАНДАРТНЫМ пользователем Windows (не админом).** Иначе любую
  user-mode защиту можно обойти (нужен драйвер — вне объёма). На админ-аккаунте это не блокиратор.
- **HTTPS из агента:** текущая сборка агента — HTTP-only (на этой машине нет GNU-ассемблера
  `as.exe`, из-за чего не собираются TLS-крейты). Варианты для прода:
  (a) агент ходит на сервер через системный `C:\Windows\System32\curl.exe` (умеет HTTPS);
  (b) доустановить MinGW binutils (`as.exe`) и вернуть `native-tls` в `Cargo.toml`;
  (c) перейти на MSVC-тулчейн Rust (Build Tools) — тогда TLS-крейты собираются штатно.
  До этого держи сервер за HTTPS-прокси, но знай, что сам агент пока говорит по HTTP.
- **Стойкость к закрытию** (служба SYSTEM + watchdog, автозапуск в HKLM, политика
  Диспетчера задач) — фаза из `PROGRESS.md`, ещё не сделана. Сейчас автозапуск — HKCU Run.
- **Ctrl+Alt+Del** из user-mode не перехватывается (это by design в Windows).
