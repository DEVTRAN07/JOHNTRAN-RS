/* Shell chung game web JOHNTRAN (DESIGN.md §5/§7): fetch API, token,
   polling state, toast lỗi. Không CDN, không animation thừa.
   Bản gộp 5 game — union API của 5 shell gốc, giữ nguyên ngữ nghĩa
   từng game đã verify:
   - Token đọc `?t=` → fallback `data-token` → fallback `window.GAME.token`;
     tên game đọc `data-game` → fallback `window.GAME.name`.
   - `api` / `apiAction` / `apiState` / `fetchState` → JSON THÔ `{ok,...}`
     (kiểu sam/tlmn, caller tự check `ok`); `action` / `state` → THROW
     khi `!ok` rồi trả JSON thô (kiểu tt/noitu).
   - `startPolling(fn, ms)`: fn 0 tham số → gọi `fn()` mỗi tick, không
     fetch (noitu/tt tự fetch trong fn); fn 1 tham số → fetch state 1 lần
     rồi gọi `fn(state)` (sam); không fn → fetch rồi gọi `onState` (tlmn)
     và `GameUI.render(state, app)` (caro). Dừng khi tab ẩn.
   - KHÔNG tự chạy polling khi tải trang: từng game tự gọi
     `pollOnce()` / `startPolling()` sau khi đăng ký render. */
(function () {
  'use strict';
  var params = new URLSearchParams(location.search);
  var GAME_OBJ = window.GAME || {};
  var TOKEN = params.get('t') || document.body.getAttribute('data-token') || GAME_OBJ.token || '';
  var GAME = document.body.getAttribute('data-game') || GAME_OBJ.name || '';
  var appEl = document.getElementById('app');
  var connEl = document.getElementById('conn');
  var toastEl = document.getElementById('toast');
  var toastTimer = null;
  var pollTimer = null;
  var onStateFn = null; // game_*.js gán: function(state, message)
  var lastState = null;

  function esc(s) {
    return String(s == null ? '' : s).replace(/[&<>\"']/g, function (c) {
      return { '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c];
    });
  }

  function setConn(text, bad) {
    if (!connEl) return;
    connEl.textContent = text;
    connEl.classList.toggle('bad', !!bad);
  }

  function toast(msg, isErr) {
    if (!toastEl) return;
    toastEl.textContent = msg;
    toastEl.hidden = false;
    toastEl.classList.add('show');
    toastEl.classList.toggle('err', !!isErr);
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(function () { toastEl.classList.remove('show'); }, 3500);
  }

  function clearToast() {
    if (!toastEl) return;
    toastEl.hidden = true;
    toastEl.classList.remove('show');
    toastEl.classList.remove('err');
    toastEl.textContent = '';
  }

  // POST action, trả JSON thô (sam: caller tự check res.ok).
  function api(action, args, name) {
    var body = { t: TOKEN, action: action, args: args || [] };
    if (name) body.name = name;
    return fetch('/game/api/' + GAME + '/action', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body)
    }).then(function (r) { return r.json(); });
  }

  // POST action, trả JSON thô (tlmn/caro: caller tự check res.ok).
  function apiAction(action, args) {
    return api(action, args);
  }

  // GET state, trả JSON thô (tlmn/sam/noitu: caller tự check res.ok).
  function apiState() {
    return fetch('/game/api/' + GAME + '/state?t=' + encodeURIComponent(TOKEN))
      .then(function (r) { return r.json(); });
  }

  // GET state, trả JSON thô (alias của apiState cho sam/noitu).
  function fetchState() {
    return apiState();
  }

  // Fetch có ném lỗi khi HTTP lỗi hoặc {ok:false} (kiểu tt).
  function apiThrow(path, body) {
    var opts = {
      method: body ? 'POST' : 'GET',
      headers: { 'Content-Type': 'application/json' },
      body: body ? JSON.stringify(body) : undefined
    };
    return fetch(path, opts).then(function (r) {
      return r.json().then(function (j) {
        if (!r.ok || j.ok === false) throw new Error(j.error || ('Lỗi ' + r.status));
        return j;
      });
    });
  }

  // POST action, THROW khi !ok, trả JSON thô (tt).
  function action(actionName, args) {
    return apiThrow('/game/api/' + GAME + '/action', { t: TOKEN, action: actionName, args: args || [] });
  }

  // GET state, THROW khi !ok, trả JSON thô (tt).
  function state() {
    return apiThrow('/game/api/' + GAME + '/state?t=' + encodeURIComponent(TOKEN));
  }

  // Nút bấm: đổi trạng thái ngay rồi gọi API; lỗi -> toast + hồi nút (tt).
  function bindAction(btn, actionName, getArgs, onOk) {
    btn.addEventListener('click', function () {
      if (btn.disabled) return;
      btn.disabled = true;
      btn.classList.add('busy');
      var label = btn.textContent;
      btn.textContent = 'Đang xử lý…';
      var args = [];
      try { args = getArgs ? getArgs() : []; } catch (e) {
        toast(e && e.message ? e.message : 'Chưa nhập đủ thông tin.');
        btn.disabled = false;
        btn.classList.remove('busy');
        btn.textContent = label;
        return;
      }
      action(actionName, args).then(function (j) {
        if (onOk) onOk(j);
      }).catch(function (e) {
        toast(e.message || 'Lỗi mạng, thử lại sau.');
      }).then(function () {
        btn.disabled = false;
        btn.classList.remove('busy');
        btn.textContent = label;
      });
    });
  }

  // Fetch state 1 lần rồi đưa vào onState / GameUI.render (tlmn/caro).
  function pollOnce() {
    if (document.hidden) return Promise.resolve(null);
    return apiState().then(function (res) {
      if (!res.ok) { toast(res.error || 'Không tải được trạng thái'); return null; }
      lastState = res.state;
      clearToast();
      setConn('Đang chơi', false);
      if (onStateFn) onStateFn(res.state, '');
      if (window.GameUI && typeof window.GameUI.render === 'function') {
        window.GameUI.render(res.state, appEl);
      }
      return res.state;
    }).catch(function () { /* mạng chập chờn: đợi kỳ poll sau */ return null; });
  }

  // Polling 2s (mặc định), dừng khi tab ẩn (DESIGN §7).
  function startPolling(fn, ms) {
    stopPolling();
    var interval = ms || 2000;
    function tick() {
      if (document.hidden) return;
      // fn 0 tham số: tự fetch + render trong fn (noitu poll, tt refreshState).
      if (typeof fn === 'function' && fn.length === 0) {
        try { fn(); } catch (e) { /* fn tự toast lỗi */ }
        return;
      }
      apiState().then(function (res) {
        if (!res.ok) { toast(res.error || 'Không tải được trạng thái'); return; }
        lastState = res.state;
        if (typeof fn === 'function') fn(res.state);
        if (onStateFn) onStateFn(res.state, '');
        if (window.GameUI && typeof window.GameUI.render === 'function') {
          window.GameUI.render(res.state, appEl);
        }
      }).catch(function () { /* mạng chập chờn: đợi kỳ poll sau */ });
    }
    tick();
    pollTimer = setInterval(tick, interval);
    document.addEventListener('visibilitychange', function () {
      if (document.hidden) stopPolling();
      else { tick(); pollTimer = setInterval(tick, interval); }
    });
  }

  function stopPolling() {
    if (pollTimer) { clearInterval(pollTimer); pollTimer = null; }
  }

  window.GameShell = {
    game: GAME,
    token: TOKEN,
    app: appEl,
    esc: esc,
    toast: toast,
    clearToast: clearToast,
    setConn: setConn,
    api: api,
    apiAction: apiAction,
    apiState: apiState,
    fetchState: fetchState,
    action: action,
    state: state,
    bindAction: bindAction,
    startPolling: startPolling,
    stopPolling: stopPolling,
    pollOnce: pollOnce,
    set onState(fn) { onStateFn = fn; },
    get onState() { return onStateFn; },
    get lastState() { return lastState; }
  };
  if (!TOKEN) {
    toast('Thiếu link game — gõ lại lệnh trong nhóm để lấy link mới.');
    setConn('Hết hạn', true);
  }
})();
