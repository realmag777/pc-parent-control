// Shared helpers for the panel pages: i18n, API calls, toasts.
(function (root) {
  'use strict';
  const LANG = (navigator.language || 'en').toLowerCase().startsWith('ru') ? 'ru' : 'en';

  const STR = {
    ru: {
      product: 'Родительский контроль', setup_title: 'Первый запуск', setup_hint: 'Задайте пароль от этой панели и основные данные. Остальное настроите потом.',
      password: 'Пароль панели (не короче 8 символов)', password2: 'Ещё раз пароль', timezone: 'Часовой пояс', child_name: 'Имя ребёнка',
      emergency: 'Аварийный код (4–12 цифр)', emergency_hint: 'Вводится прямо на экране блокировки и работает даже без интернета. Можно продиктовать по телефону.',
      start: 'Начать', login_title: 'Вход', login: 'Войти', wrong_password: 'Неверный пароль', locked_wait: 'Слишком много попыток. Подождите {n} с.',
      pw_mismatch: 'Пароли не совпадают', pw_short: 'Пароль слишком короткий',
      tab_now: 'Сейчас', tab_schedule: 'Расписание', tab_controls: 'Запреты', tab_journal: 'Журнал', tab_settings: 'Настройки',
      open: 'Открыт', locked: 'Заблокирован', r_manual: 'вручную', r_hours: 'не время', r_limit: 'лимит на сегодня исчерпан', r_offline: 'нет связи', r_unpaired: 'не привязан',
      used: 'Сегодня: {used} из {limit}', used_nolimit: 'Сегодня: {used}', no_limit: 'без лимита', left: 'До блокировки: {n}', until: 'Открыт до {t}',
      lock_now: 'Заблокировать сейчас', unlock_manual: 'Снять ручную блокировку', open_for: 'Открыть на', add_time: 'Добавить к лимиту', back_schedule: 'Вернуть к расписанию',
      computers: 'Компьютеры', add_computer: '+ Добавить компьютер', online: 'в сети', offline: 'не в сети, был {t}', never: 'ещё не подключался',
      child_admin: 'У ребёнка права администратора — он может удалить программу', rename: 'Переименовать', unpair: 'Отвязать', repair: 'Привязать заново',
      pair_title: 'Код для установки', pair_hint: 'Запустите установщик на компьютере ребёнка и введите адрес и этот код. Код действует до {t}.', server_addr: 'Адрес сервера', close: 'Закрыть',
      device_name: 'Название компьютера (например, «Ноутбук Ани»)', ok: 'Готово', cancel: 'Отмена', confirm_unpair: 'Отвязать «{n}»? Компьютер перестанет получать команды.',
      days: ['Пн', 'Вт', 'Ср', 'Чт', 'Пт', 'Сб', 'Вс'], allowed: 'Когда можно', limit_min: 'Лимит, мин',
      schedule_hint: 'Например: 16:00-20:00 или 10:00-13:00, 15:00-21:00. «весь день» — без ограничений по часам, пусто — нельзя весь день. Лимит 0 — без лимита.',
      tpl_school: 'Шаблон: будни/выходные', tpl_copy: 'Все дни как понедельник', save: 'Сохранить', saved: 'Сохранено', whole_day: 'весь день',
      message: 'Сообщение на экране блокировки', sites: 'Запрещённые сайты (по одному в строке)', apps: 'Запрещённые программы (имя .exe, по одному в строке)',
      internet_off: 'Отключить интернет на этом компьютере', fail_closed: 'Блокировать полностью, если нет связи с сервером дольше (мин)', fail_closed_off: '0 — не блокировать',
      only_alerts: 'Только тревоги', all_events: 'Все события', confirm: 'Принять', confirm_all: 'Принять все', more: 'Показать ещё',
      tz: 'Часовой пояс', set_code: 'Задать аварийный код', code_set: 'Код задан', code_not_set: 'Код не задан',
      totp: 'Код из приложения (Google Authenticator и т. п.)', totp_hint: 'Отсканируйте QR в приложении. Код меняется каждые 30 секунд и открывает компьютер даже без интернета.',
      current_code: 'Текущий код: {c} (ещё {s} с)', regen: 'Сменить ключ', regen_confirm: 'Сменить ключ? Старый QR в телефоне перестанет работать.',
      mcp: 'Доступ для MCP-агента', mcp_hint: 'Ключ для подключения вашего ИИ-агента к этому серверу. Показывается один раз.', mcp_create: 'Создать новый ключ',
      change_pw: 'Сменить пароль панели', current_pw: 'Текущий пароль', new_pw: 'Новый пароль', logout: 'Выйти', add_child: '+ Ребёнок', child_name_prompt: 'Имя ребёнка',
      min: 'мин', h: 'ч', error: 'Ошибка: {e}', alerts: 'Тревоги',
    },
    en: {
      product: 'Parental control', setup_title: 'First run', setup_hint: 'Set the panel password and the basics. Everything else can wait.',
      password: 'Panel password (8+ characters)', password2: 'Password again', timezone: 'Time zone', child_name: "Child's name",
      emergency: 'Emergency code (4–12 digits)', emergency_hint: 'Typed on the lock screen; works even without internet. You can dictate it by phone.',
      start: 'Start', login_title: 'Sign in', login: 'Sign in', wrong_password: 'Wrong password', locked_wait: 'Too many attempts. Wait {n} s.',
      pw_mismatch: 'Passwords do not match', pw_short: 'Password is too short',
      tab_now: 'Now', tab_schedule: 'Schedule', tab_controls: 'Controls', tab_journal: 'Journal', tab_settings: 'Settings',
      open: 'Open', locked: 'Locked', r_manual: 'manually', r_hours: 'outside hours', r_limit: "today's limit used up", r_offline: 'no connection', r_unpaired: 'not paired',
      used: 'Today: {used} of {limit}', used_nolimit: 'Today: {used}', no_limit: 'no limit', left: 'Until lock: {n}', until: 'Open until {t}',
      lock_now: 'Lock now', unlock_manual: 'Remove manual lock', open_for: 'Open for', add_time: 'Add to the limit', back_schedule: 'Back to the schedule',
      computers: 'Computers', add_computer: '+ Add computer', online: 'online', offline: 'offline, last seen {t}', never: 'never connected',
      child_admin: 'The child has administrator rights and could remove the program', rename: 'Rename', unpair: 'Unpair', repair: 'Pair again',
      pair_title: 'Setup code', pair_hint: "Run the installer on the child's PC and enter the address and this code. Valid until {t}.", server_addr: 'Server address', close: 'Close',
      device_name: 'Computer name (e.g. "Anna\'s laptop")', ok: 'OK', cancel: 'Cancel', confirm_unpair: 'Unpair "{n}"? It will stop receiving commands.',
      days: ['Mon', 'Tue', 'Wed', 'Thu', 'Fri', 'Sat', 'Sun'], allowed: 'Allowed', limit_min: 'Limit, min',
      schedule_hint: 'E.g. 16:00-20:00 or 10:00-13:00, 15:00-21:00. "all day" = no hour limit, empty = not at all. Limit 0 = no limit.',
      tpl_school: 'Template: weekdays/weekend', tpl_copy: 'Every day like Monday', save: 'Save', saved: 'Saved', whole_day: 'all day',
      message: 'Message on the lock screen', sites: 'Blocked sites (one per line)', apps: 'Blocked programs (.exe name, one per line)',
      internet_off: 'Turn off the internet on this computer', fail_closed: 'Lock completely when the server is silent longer than (min)', fail_closed_off: '0 = never',
      only_alerts: 'Alerts only', all_events: 'All events', confirm: 'Confirm', confirm_all: 'Confirm all', more: 'Show more',
      tz: 'Time zone', set_code: 'Set emergency code', code_set: 'Code is set', code_not_set: 'Code is not set',
      totp: 'Authenticator code (Google Authenticator etc.)', totp_hint: 'Scan the QR in the app. The code changes every 30 s and unlocks the PC even offline.',
      current_code: 'Current code: {c} ({s} s left)', regen: 'New key', regen_confirm: 'Create a new key? The old QR in your phone stops working.',
      mcp: 'Access for an MCP agent', mcp_hint: 'Key for connecting your AI agent to this server. Shown once.', mcp_create: 'Create a new key',
      change_pw: 'Change panel password', current_pw: 'Current password', new_pw: 'New password', logout: 'Sign out', add_child: '+ Child', child_name_prompt: "Child's name",
      min: 'min', h: 'h', error: 'Error: {e}', alerts: 'Alerts',
    },
  };

  function t(key, vars) {
    let s = (STR[LANG] && STR[LANG][key]) ?? STR.en[key] ?? key;
    if (vars && typeof s === 'string') for (const [k, v] of Object.entries(vars)) s = s.replaceAll(`{${k}}`, v);
    return s;
  }

  async function api(method, path, body) {
    const r = await fetch(path, {
      method,
      credentials: 'same-origin',
      headers: { 'Content-Type': 'application/json', 'X-Requested-With': 'panel' },
      body: body === undefined ? undefined : JSON.stringify(body),
    });
    let j = {};
    try { j = await r.json(); } catch { /* empty */ }
    if (r.status === 401 && path.startsWith('/admin/api/')) { location.href = '/login'; throw new Error('login'); }
    if (!r.ok) { const e = new Error(j.detail || `HTTP ${r.status}`); e.status = r.status; e.body = j; throw e; }
    return j;
  }

  let toastTimer;
  function toast(msg) {
    let el = document.querySelector('.toast');
    if (!el) { el = document.createElement('div'); el.className = 'toast'; document.body.appendChild(el); }
    el.textContent = msg;
    el.classList.add('show');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.classList.remove('show'), 2600);
  }

  const esc = (s) => String(s ?? '').replace(/[&<>"']/g, (c) => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  root.P = { LANG, t, api, toast, esc };
})(window);
