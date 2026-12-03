// Parent's panel: one page, five tabs, plain JS on the admin API.
(function () {
  'use strict';
  const { t, api, toast, esc, LANG } = P;
  const $ = (s, el = document) => el.querySelector(s);
  const state = { status: null, childId: Number(localStorage.getItem('childId')) || null, tab: 'now', journalDays: 3, alertsOnly: false, totpTimer: null };

  // ---------- helpers ----------
  const fmtMin = (m) => (m >= 60 ? `${Math.floor(m / 60)} ${t('h')}${m % 60 ? ` ${m % 60} ${t('min')}` : ''}` : `${m} ${t('min')}`);
  const hhmm = (ms) => new Date(ms).toLocaleTimeString(LANG, { hour: '2-digit', minute: '2-digit' });
  const when = (ms) => new Date(ms).toLocaleString(LANG, { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
  const child = () => state.status && state.status.children.find((c) => c.id === state.childId);
  const minToStr = (m) => `${String(Math.floor(m / 60)).padStart(2, '0')}:${String(m % 60).padStart(2, '0')}`;
  const windowsToText = (ws) => (ws.length === 1 && ws[0][0] === 0 && ws[0][1] === 1440 ? t('whole_day') : ws.map((w) => `${minToStr(w[0])}-${minToStr(w[1])}`).join(', '));
  function textToWindows(s) {
    const v = s.trim().toLowerCase();
    if (!v || v === '-') return [];
    if (['весь день', 'all day', '*', '24h'].includes(v)) return [[0, 1440]];
    return v.split(/[,;]/).map((part) => {
      const m = part.trim().match(/^(\d{1,2})(?::(\d{2}))?\s*-\s*(\d{1,2})(?::(\d{2}))?$/);
      if (!m) throw new Error(part);
      const a = +m[1] * 60 + +(m[2] || 0), b = +m[3] * 60 + +(m[4] || 0);
      if (a >= b || b > 1440) throw new Error(part);
      return [a, b];
    });
  }
  async function act(fn, okMsg) {
    try { const r = await fn(); if (okMsg) toast(okMsg); return r; } catch (e) { if (e.message !== 'login') toast(t('error', { e: e.message })); return null; }
  }
  function modal(html) { $('#modalBody').innerHTML = html; $('#modal').classList.add('show'); }
  function closeModal() { $('#modal').classList.remove('show'); }
  $('#modal').addEventListener('click', (e) => { if (e.target.id === 'modal') closeModal(); });

  // ---------- data ----------
  async function load() {
    const s = await api('GET', '/admin/api/status');
    state.status = s;
    if (!s.children.some((c) => c.id === state.childId)) state.childId = s.children[0] ? s.children[0].id : null;
    const sel = $('#child');
    sel.innerHTML = s.children.map((c) => `<option value="${c.id}" ${c.id === state.childId ? 'selected' : ''}>${esc(c.name)}</option>`).join('');
    sel.style.display = s.children.length ? '' : 'none';
    renderTabs();
  }

  // ---------- tabs ----------
  const TABS = ['now', 'schedule', 'controls', 'journal', 'settings'];
  function renderTabs() {
    const alerts = state.status ? state.status.alerts_unacked : 0;
    $('#tabs').innerHTML = TABS.map((k) => `<button data-tab="${k}" class="${state.tab === k ? 'on' : ''}">${t('tab_' + k)}${k === 'journal' && alerts ? ` <span class="badge">${alerts}</span>` : ''}</button>`).join('');
  }
  $('#tabs').addEventListener('click', async (e) => {
    const b = e.target.closest('button');
    if (!b) return;
    state.tab = b.dataset.tab;
    await load().catch(() => {}); // never draw a tab from stale data
    render();
  });
  $('#child').addEventListener('change', (e) => { state.childId = Number(e.target.value); localStorage.setItem('childId', state.childId); render(); });
  $('#addChild').addEventListener('click', async () => {
    const name = prompt(t('child_name_prompt'));
    if (name && name.trim()) { const r = await act(() => api('POST', '/admin/api/children', { name: name.trim() })); if (r) { state.childId = r.id; await load(); render(); } }
  });

  function render() {
    clearInterval(state.totpTimer);
    const c = child();
    const v = $('#view');
    if (!c && state.tab !== 'settings' && state.tab !== 'journal') { v.innerHTML = `<div class="card"><button class="primary" id="mk">${t('add_child')}</button></div>`; $('#mk').onclick = () => $('#addChild').click(); return; }
    ({ now: renderNow, schedule: renderSchedule, controls: renderControls, journal: renderJournal, settings: renderSettings })[state.tab](v, c);
  }

  // ---------- Now ----------
  function renderNow(v, c) {
    const d = c.decision, st = c.state;
    const reasons = { manual: t('r_manual'), hours: t('r_hours'), limit: t('r_limit'), offline: t('r_offline'), unpaired: t('r_unpaired') };
    const limit = (c.policy.days[weekdayIndex(c.date)] || {}).limit_min || 0;
    const used = Math.floor(st.used_sec / 60);
    const grant = st.grant_until_ms && st.grant_until_ms > Date.now();
    const devs = c.devices.map((dv) => `
      <div class="item"><div class="what">
        <div><span class="dot ${dv.online ? 'on' : ''}"></span><b>${esc(dv.name)}</b>
        ${dv.locked ? `<span class="chip">${t('locked')}</span>` : ''}</div>
        <div class="muted">${dv.online ? t('online') : dv.last_seen_ms ? t('offline', { t: when(dv.last_seen_ms) }) : t('never')}${dv.client_version ? ` · v${esc(dv.client_version)}` : ''}</div>
        ${dv.child_admin ? `<div class="warn">⚠ ${t('child_admin')}</div>` : ''}
      </div><div class="row">
        <button data-ren="${dv.id}">${t('rename')}</button><button data-rep="${dv.id}">${t('repair')}</button><button class="danger" data-unp="${dv.id}" data-name="${esc(dv.name)}">${t('unpair')}</button>
      </div></div>`).join('');
    v.innerHTML = `
      <div class="card">
        <div class="state ${d.locked ? 'locked' : 'open'}">${d.locked ? `${t('locked')} — ${reasons[d.reason] || ''}` : t('open')}</div>
        <div class="big" style="margin-top:6px">${limit ? t('used', { used: fmtMin(used), limit: fmtMin(limit + st.extra_min) }) : t('used_nolimit', { used: fmtMin(used) })}</div>
        <div class="muted">${grant ? t('until', { t: hhmm(st.grant_until_ms) }) : d.minutes_left != null && !d.locked ? t('left', { n: fmtMin(d.minutes_left) }) : ''}</div>
      </div>
      <div class="card">
        <div class="row">${st.manual_lock ? `<button class="primary" id="unlockManual">${t('unlock_manual')}</button>` : `<button class="primary" id="lockNow">${t('lock_now')}</button>`}</div>
        <label>${t('open_for')}</label>
        <div class="row">${[30, 60, 120].map((m) => `<button data-open="${m}">${fmtMin(m)}</button>`).join('')}</div>
        <label>${t('add_time')}</label>
        <div class="row">${[15, 30, 60].map((m) => `<button data-extra="${m}">+${fmtMin(m)}</button>`).join('')}</div>
        <div class="row" style="margin-top:12px"><button id="clear">${t('back_schedule')}</button></div>
      </div>
      <div class="card"><h2>${t('computers')}</h2><div class="list">${devs}</div>
        <div class="row" style="margin-top:10px"><button class="primary" id="addPc">${t('add_computer')}</button></div></div>`;
    const id = c.id;
    const after = async (p) => { const r = await act(() => p); if (r) { await load(); render(); } };
    $('#lockNow') && ($('#lockNow').onclick = () => after(api('POST', `/admin/api/children/${id}/lock`, { on: true })));
    $('#unlockManual') && ($('#unlockManual').onclick = () => after(api('POST', `/admin/api/children/${id}/lock`, { on: false })));
    v.querySelectorAll('[data-open]').forEach((b) => { b.onclick = () => after(api('POST', `/admin/api/children/${id}/unlock`, { minutes: +b.dataset.open })); });
    v.querySelectorAll('[data-extra]').forEach((b) => { b.onclick = () => after(api('POST', `/admin/api/children/${id}/extra`, { minutes: +b.dataset.extra })); });
    $('#clear').onclick = () => after(api('POST', `/admin/api/children/${id}/clear`));
    $('#addPc').onclick = () => addComputer(id);
    v.querySelectorAll('[data-ren]').forEach((b) => { b.onclick = async () => { const n = prompt(t('rename')); if (n && n.trim()) after(api('PATCH', `/admin/api/devices/${b.dataset.ren}`, { name: n.trim() })); }; });
    v.querySelectorAll('[data-unp]').forEach((b) => { b.onclick = () => { if (confirm(t('confirm_unpair', { n: b.dataset.name }))) after(api('DELETE', `/admin/api/devices/${b.dataset.unp}`)); }; });
    v.querySelectorAll('[data-rep]').forEach((b) => { b.onclick = () => showPairCode(api('POST', '/admin/api/pairing', { device_id: +b.dataset.rep })); });
  }
  function weekdayIndex(date) { const d = new Date(date + 'T12:00:00Z').getUTCDay(); return (d + 6) % 7; }

  function addComputer(childId) {
    modal(`<label>${t('device_name')}</label><input id="pcName" maxlength="60"><div class="row" style="margin-top:12px;justify-content:flex-end"><button id="mc">${t('cancel')}</button><button class="primary" id="mo">${t('ok')}</button></div>`);
    $('#pcName').focus();
    $('#mc').onclick = closeModal;
    $('#mo').onclick = () => { const n = $('#pcName').value.trim(); if (n) showPairCode(api('POST', '/admin/api/pairing', { child_id: childId, device_name: n })); };
  }
  async function showPairCode(promise) {
    const r = await act(() => promise);
    if (!r) return;
    modal(`<h2 style="margin-top:0">${t('pair_title')}</h2><div class="muted">${t('server_addr')}</div><div class="big">${esc(location.host)}</div>
      <div class="code">${esc(r.code)}</div><p class="muted">${t('pair_hint', { t: hhmm(r.expires_ms) })}</p>
      <div class="row" style="justify-content:flex-end"><button class="primary" id="mc">${t('close')}</button></div>`);
    $('#mc').onclick = async () => { closeModal(); await load(); render(); };
  }

  // ---------- Schedule ----------
  function renderSchedule(v, c) {
    const days = t('days');
    const rows = c.policy.days.map((d, i) => `<div>${days[i]}</div><input data-w="${i}" value="${esc(windowsToText(d.windows))}"><input data-l="${i}" inputmode="numeric" value="${d.limit_min}">`).join('');
    v.innerHTML = `<div class="card"><p class="hint">${t('schedule_hint')}</p>
      <div class="grid"><div class="h"></div><div class="h">${t('allowed')}</div><div class="h">${t('limit_min')}</div>${rows}</div>
      <div class="row" style="margin-top:12px"><button id="tpl1">${t('tpl_school')}</button><button id="tpl2">${t('tpl_copy')}</button><span style="flex:1"></span><button class="primary" id="save">${t('save')}</button></div></div>`;
    $('#tpl1').onclick = () => v.querySelectorAll('[data-w]').forEach((el, i) => { el.value = i < 5 ? '16:00-20:00' : '10:00-13:00, 15:00-21:00'; v.querySelector(`[data-l="${i}"]`).value = i < 5 ? 120 : 240; });
    $('#tpl2').onclick = () => { const w = v.querySelector('[data-w="0"]').value, l = v.querySelector('[data-l="0"]').value; v.querySelectorAll('[data-w]').forEach((el, i) => { el.value = w; v.querySelector(`[data-l="${i}"]`).value = l; }); };
    $('#save').onclick = async () => {
      let ok = true;
      const out = c.policy.days.map((_, i) => {
        const wEl = v.querySelector(`[data-w="${i}"]`), lEl = v.querySelector(`[data-l="${i}"]`);
        wEl.classList.remove('bad'); lEl.classList.remove('bad');
        let windows = [];
        try { windows = textToWindows(wEl.value); } catch { wEl.classList.add('bad'); ok = false; }
        const limit = Number(lEl.value || 0);
        if (!Number.isInteger(limit) || limit < 0 || limit > 1440) { lEl.classList.add('bad'); ok = false; }
        return { windows, limit_min: limit };
      });
      if (!ok) return;
      const r = await act(() => api('PATCH', `/admin/api/children/${c.id}`, { policy: { days: out, fail_closed_min: c.policy.fail_closed_min } }), t('saved'));
      if (r) await load();
    };
  }

  // ---------- Controls ----------
  function renderControls(v, c) {
    const e = c.enforcement;
    v.innerHTML = `<div class="card">
      <label for="msg">${t('message')}</label><input id="msg" maxlength="200" value="${esc(c.message || '')}">
      <label for="sites">${t('sites')}</label><textarea id="sites">${esc(e.sites.join('\n'))}</textarea>
      <label for="apps">${t('apps')}</label><textarea id="apps" placeholder="roblox.exe">${esc(e.apps.join('\n'))}</textarea>
      <label class="row" style="font-weight:400"><input type="checkbox" id="inet" style="width:auto" ${e.internet_off ? 'checked' : ''}> ${t('internet_off')}</label>
      <label for="fc">${t('fail_closed')} <span class="hint">${t('fail_closed_off')}</span></label><input id="fc" inputmode="numeric" value="${c.policy.fail_closed_min}">
      <div class="row" style="margin-top:12px;justify-content:flex-end"><button class="primary" id="save">${t('save')}</button></div></div>`;
    $('#save').onclick = async () => {
      const lines = (id) => $(id).value.split('\n').map((s) => s.trim()).filter(Boolean);
      const fc = Number($('#fc').value || 0);
      const r = await act(async () => {
        await api('PATCH', `/admin/api/children/${c.id}`, {
          message: $('#msg').value.trim() || null,
          enforcement: { sites: lines('#sites'), apps: lines('#apps'), internet_off: $('#inet').checked },
          policy: { days: c.policy.days, fail_closed_min: Number.isInteger(fc) ? fc : 0 },
        });
        return true;
      }, t('saved'));
      if (r) { await load(); render(); }
    };
  }

  // ---------- Journal ----------
  const EVENT_TEXT = {
    ru: {
      device_paired: 'Компьютер привязан', device_unpaired: 'Компьютер отвязан', pc_unlock: 'Открыт кодом на компьютере', timed_unlock: 'Открыт на время из панели',
      manual_lock_set: 'Заблокирован вручную', manual_lock_cleared: 'Ручная блокировка снята', extra_time: 'Добавлено время', back_to_schedule: 'Возврат к расписанию',
      policy_changed: 'Изменено расписание', controls_changed: 'Изменены запреты', tamper_lockscreen_killed: 'Экран блокировки закрывали — сеанс завершён',
      tamper_guardian_repaired: 'Сторож починил установку', tamper_service_stopped: 'Служба была остановлена', tamper_agent_restarted: 'Служба перезапускалась без причины',
      tamper_agent_silent: 'Компьютер замолчал (возможно, вмешательство)', tamper_child_admin: 'Ребёнок получил права администратора', child_admin_removed: 'Права администратора у ребёнка убраны',
      clock_drift: 'Часы компьютера сбиты', agent_started: 'Компьютер включился', agent_shutdown: 'Компьютер выключен', agent_offline: 'Компьютер был без связи',
      agent_uninstalled: 'Программа удалена', agent_updated: 'Программа обновлена', pairing_code_created: 'Создан код привязки', pairing_failed: 'Неверный код привязки',
      pairing_code_invalidated: 'Код привязки сброшен после попыток подбора', admin_login: 'Вход в панель', admin_login_failed: 'Неудачный вход в панель',
      admin_login_locked: 'Вход в панель заблокирован после попыток подбора', emergency_code_changed: 'Изменён аварийный код', totp_regenerated: 'Новый ключ для приложения',
      child_added: 'Добавлен ребёнок', child_removed: 'Удалён ребёнок', setup_completed: 'Панель настроена', admin_password_changed: 'Изменён пароль панели', api_token_created: 'Создан ключ MCP',
      wall_unavailable_logoff: 'Экран блокировки не запускался — сеанс завершён', pipe_client_rejected: 'Чужая программа пыталась подключиться к службе',
    },
    en: {
      device_paired: 'Computer paired', device_unpaired: 'Computer unpaired', pc_unlock: 'Unlocked with a code on the PC', timed_unlock: 'Opened for a while from the panel',
      manual_lock_set: 'Locked manually', manual_lock_cleared: 'Manual lock removed', extra_time: 'Time added', back_to_schedule: 'Back to the schedule',
      policy_changed: 'Schedule changed', controls_changed: 'Controls changed', tamper_lockscreen_killed: 'Lock screen was closed repeatedly; session logged off',
      tamper_guardian_repaired: 'Guardian repaired the install', tamper_service_stopped: 'The service was stopped', tamper_agent_restarted: 'The service restarted without reason',
      tamper_agent_silent: 'The computer went silent (possible tampering)', tamper_child_admin: 'The child got administrator rights', child_admin_removed: "Child's admin rights removed",
      clock_drift: "The computer's clock is off", agent_started: 'Computer started', agent_shutdown: 'Computer shut down', agent_offline: 'Computer was offline',
      agent_uninstalled: 'Program uninstalled', agent_updated: 'Program updated', pairing_code_created: 'Pairing code created', pairing_failed: 'Wrong pairing code',
      pairing_code_invalidated: 'Pairing code dropped after guessing attempts', admin_login: 'Panel sign-in', admin_login_failed: 'Failed panel sign-in',
      admin_login_locked: 'Panel sign-in blocked after guessing attempts', emergency_code_changed: 'Emergency code changed', totp_regenerated: 'New authenticator key',
      child_added: 'Child added', child_removed: 'Child removed', setup_completed: 'Panel set up', admin_password_changed: 'Panel password changed', api_token_created: 'MCP key created',
      wall_unavailable_logoff: 'Lock screen could not start; session logged off', pipe_client_rejected: 'Another program tried to talk to the service',
    },
  };
  const evText = (e) => (EVENT_TEXT[LANG] && EVENT_TEXT[LANG][e.type]) || e.type.replaceAll('_', ' ');
  async function renderJournal(v) {
    const q = `days=${state.journalDays}${state.alertsOnly ? '&alerts=1' : ''}${state.childId ? '' : ''}`;
    const r = await act(() => api('GET', `/admin/api/events?${q}`));
    if (!r) return;
    const items = r.events.map((e) => `<div class="item"><div class="time">${when(e.ts_ms)}</div><div class="what ${e.alert && !e.acked ? 'alert' : ''}">${esc(evText(e))}
      ${e.details && e.details.minutes ? ` · ${fmtMin(e.details.minutes)}` : ''}${e.device_name ? ` <span class="muted">· ${esc(e.device_name)}</span>` : ''}</div>
      ${e.alert && !e.acked ? `<button data-ack="${e.id}">${t('confirm')}</button>` : ''}</div>`).join('');
    v.innerHTML = `<div class="card"><div class="row"><button id="flt">${state.alertsOnly ? t('all_events') : t('only_alerts')}</button><span style="flex:1"></span>
      ${state.status.alerts_unacked ? `<button id="ackAll">${t('confirm_all')}</button>` : ''}</div><div class="list" style="margin-top:8px">${items}</div>
      <div class="row" style="margin-top:10px"><button id="more">${t('more')}</button></div></div>`;
    $('#flt').onclick = () => { state.alertsOnly = !state.alertsOnly; render(); };
    $('#more').onclick = () => { state.journalDays = Math.min(30, state.journalDays + 7); render(); };
    $('#ackAll') && ($('#ackAll').onclick = async () => { await act(() => api('POST', '/admin/api/alerts/ack', {})); await load(); render(); });
    v.querySelectorAll('[data-ack]').forEach((b) => { b.onclick = async () => { await act(() => api('POST', '/admin/api/alerts/ack', { ids: [+b.dataset.ack] })); await load(); render(); }; });
  }

  // ---------- Settings ----------
  async function renderSettings(v) {
    const s = await act(() => api('GET', '/admin/api/settings'));
    if (!s) return;
    const zones = Intl.supportedValuesOf ? Intl.supportedValuesOf('timeZone') : [s.timezone];
    v.innerHTML = `
      <div class="card"><label for="tz">${t('tz')}</label><select id="tz">${zones.map((z) => `<option ${z === s.timezone ? 'selected' : ''}>${esc(z)}</option>`).join('')}</select></div>
      <div class="card"><h2>${t('totp')}</h2><p class="hint">${t('totp_hint')}</p>
        <div class="center"><div class="qr" id="qr"></div><div class="muted" style="margin-top:6px;font-family:monospace;word-break:break-all">${esc(s.totp_secret)}</div>
        <div class="big" id="cur" style="margin-top:8px"></div></div>
        <div class="row" style="margin-top:10px"><button id="regen">${t('regen')}</button></div></div>
      <div class="card"><h2>${t('set_code')}</h2><p class="hint">${t('emergency_hint')} — ${s.has_emergency_code ? t('code_set') : t('code_not_set')}</p>
        <div class="row"><input id="ecode" inputmode="numeric" maxlength="12" style="max-width:200px"><button class="primary" id="setCode">${t('save')}</button></div></div>
      <div class="card"><h2>${t('mcp')}</h2><p class="hint">${t('mcp_hint')}</p><div id="tok" class="muted" style="font-family:monospace;word-break:break-all"></div>
        <div class="row" style="margin-top:8px"><button id="mkTok">${t('mcp_create')}</button></div></div>
      <div class="card"><h2>${t('change_pw')}</h2><label>${t('current_pw')}</label><input type="password" id="pw0"><label>${t('new_pw')}</label><input type="password" id="pw1">
        <div class="row" style="margin-top:10px;justify-content:space-between"><button id="logout">${t('logout')}</button><button class="primary" id="chPw">${t('save')}</button></div></div>`;
    $('#qr').innerHTML = QR.toSvg(QR.encode(s.totp_uri, 'M'), 5, 2);
    const tick = async () => { const c = await api('GET', '/admin/api/totp/code').catch(() => null); if (c && $('#cur')) $('#cur').textContent = t('current_code', { c: c.code.replace(/(\d{3})(\d{3})/, '$1 $2'), s: c.seconds_left }); };
    tick(); state.totpTimer = setInterval(tick, 1000);
    $('#tz').onchange = (e) => act(() => api('PATCH', '/admin/api/settings', { timezone: e.target.value }), t('saved'));
    $('#regen').onclick = async () => { if (confirm(t('regen_confirm'))) { await act(() => api('POST', '/admin/api/totp/regenerate')); render(); } };
    $('#setCode').onclick = async () => { const r = await act(() => api('POST', '/admin/api/emergency_code', { code: $('#ecode').value }), t('saved')); if (r) render(); };
    $('#mkTok').onclick = async () => { const r = await act(() => api('POST', '/admin/api/api_token')); if (r) $('#tok').textContent = r.token; };
    $('#chPw').onclick = async () => { const r = await act(() => api('POST', '/admin/api/password', { current: $('#pw0').value, new: $('#pw1').value })); if (r) location.href = '/login'; };
    $('#logout').onclick = async () => { await api('POST', '/api/logout'); location.href = '/login'; };
  }

  // ---------- start ----------
  document.title = t('product');
  $('#product').textContent = t('product');
  $('#addChild').textContent = t('add_child');
  load().then(render);
  // Refresh the "Now" tab every 5 s, but redraw only when something changed, so a
  // click is never lost to a redraw.
  setInterval(async () => {
    if (state.tab !== 'now' || $('#modal').classList.contains('show')) return;
    const sig = () => JSON.stringify(state.status, (k, v) => (k === 'last_seen_ms' ? undefined : v));
    const before = sig();
    await load().catch(() => {});
    if (sig() !== before) render();
  }, 5000);
})();
