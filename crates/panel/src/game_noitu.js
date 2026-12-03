// UI Nối Từ — chơi trên web (DESIGN.md §7/§8).
// Chuỗi từ đã nối, ô nhập từ, tới lượt ai, đếm ngược (solo 60s / tốc độ
// 60s), lịch sử nước đi, bảng điểm. Polling state 2s, dừng khi tab ẩn.
// Sự kiện kết thúc vòng bot gửi riêng 1 tin vào nhóm (§2b) — web chỉ
// hiện kết quả, không gửi tin theo từng từ nối.
(function () {
  'use strict';
  var S = window.GameShell;
  var app = document.getElementById('app');
  var lastState = null;
  var lastText = '';
  var remainMs = null; // đếm ngược hiển thị (cập nhật mỗi giây ở client)
  var remainTimer = null;

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined && text !== null) e.textContent = text;
    return e;
  }

  function btn(label, cls, fn) {
    var b = el('button', cls || '', label);
    b.type = 'button';
    b.addEventListener('click', function () {
      b.disabled = true; // phản hồi ngay: khóa nút khi đang gọi API
      Promise.resolve()
        .then(fn)
        .catch(function (e) { S.toast(e.message || 'Lỗi không rõ'); })
        .finally(function () { b.disabled = false; });
    });
    return b;
  }

  // Gọi action rồi render state mới + hiện text trả về (nếu có).
  async function doAction(action, args) {
    var data = await S.api(action, args || []);
    if (!data.ok) throw new Error(data.error || 'Lỗi không rõ');
    lastText = data.text || '';
    render(data.state || lastState, lastText);
    return data;
  }

  function fmtRemain(ms) {
    if (ms === null || ms === undefined) return '';
    var s = Math.max(0, Math.ceil(ms / 1000));
    return '⏱ Còn ' + s + ' giây';
  }

  function startRemainTicker() {
    if (remainTimer) return;
    remainTimer = setInterval(function () {
      if (remainMs === null) return;
      remainMs = Math.max(0, remainMs - 1000);
      var n = document.getElementById('cd');
      if (n) {
        n.textContent = fmtRemain(remainMs);
        n.classList.toggle('low', remainMs <= 10000 && remainMs > 0);
      }
    }, 1000);
  }

  function playersList(players) {
    var ul = el('ul', 'players');
    (players || []).forEach(function (p) {
      var li = el('li');
      li.appendChild(el('span', '', p.name || p.uid));
      li.appendChild(el('span', 'pts', String(p.points || 0) + ' điểm'));
      ul.appendChild(li);
    });
    return ul;
  }

  function historyList(history) {
    var ul = el('ul', 'hist');
    var items = (history || []).slice(-30);
    items.forEach(function (h, i) {
      var li = el('li');
      li.appendChild(el('b', '', (i + 1) + '. '));
      li.appendChild(document.createTextNode(h));
      ul.appendChild(li);
    });
    if (!items.length) ul.appendChild(el('li', 'muted', 'Chưa có nước đi nào.'));
    return ul;
  }

  function resultBlock(text) {
    if (!text) return null;
    var sec = el('section', 'panel');
    sec.appendChild(el('h2', '', 'Kết quả'));
    sec.appendChild(el('pre', 'text', text));
    return sec;
  }

  function boardView(st) {
    var sec = el('section', 'panel');
    sec.appendChild(el('h2', '', st.kind === 'solo' ? 'Đấu Bot' : st.kind === 'quick' ? 'Tốc Độ — 60 giây' : 'Nối Từ'));
    sec.appendChild(el('div', 'current', st.current || '—'));
    sec.appendChild(el('div', 'last', 'Nối tiếp: ' + (st.last || '—')));
    var turn = el('div', 'turn' + (st.is_my_turn ? ' me' : ''));
    turn.textContent = st.is_my_turn ? '👉 Tới lượt bạn' : '⏳ Lượt của ' + (st.turn_name || '…');
    sec.appendChild(turn);
    if (st.remaining_ms !== null && st.remaining_ms !== undefined) {
      remainMs = st.remaining_ms;
      var cd = el('div', 'countdown', fmtRemain(st.remaining_ms));
      cd.id = 'cd';
      if (st.remaining_ms <= 10000) cd.classList.add('low');
      sec.appendChild(cd);
      startRemainTicker();
    } else {
      remainMs = null;
    }
    if (st.kind === 'solo') {
      sec.appendChild(el('p', 'small', 'Sai tối đa 3 lần · Đúng: +1 điểm · Thắng Bot: +5⭐'));
      sec.appendChild(el('p', '', 'Điểm ván: ' + (st.score || 0) + ' · Sai: ' + (st.wrong || 0) + '/3'));
    }
    if (st.kind === 'quick') {
      sec.appendChild(el('p', 'small', 'Đúng: +1 điểm, +1 giây · Sai: −5 giây'));
      sec.appendChild(el('p', '', 'Điểm: ' + (st.score || 0) + ' · Đúng: ' + (st.moves || 0) + ' · Sai: ' + (st.wrong || 0)));
    }
    // Ô nhập từ.
    var row = el('div', 'row');
    var input = el('input');
    input.type = 'text';
    input.placeholder = 'Nhập cụm nối tiếp…';
    input.autocomplete = 'off';
    input.setAttribute('enterkeyhint', 'send');
    var send = btn('Gửi', 'primary', async function () {
      var v = input.value.trim();
      if (!v) return;
      input.value = '';
      await doAction('play', [v]);
    });
    input.addEventListener('keydown', function (e) {
      if (e.key === 'Enter') { e.preventDefault(); send.click(); }
    });
    row.appendChild(input);
    row.appendChild(send);
    sec.appendChild(row);
    if (st.kind === 'classic' || st.kind === 'room_active') {
      var row2 = el('div', 'btnrow');
      row2.appendChild(btn('Bỏ lượt', '', function () { return doAction('pass'); }));
      row2.appendChild(btn('Rời ván', '', function () { return doAction('leave'); }));
      row2.appendChild(btn('Dừng ván', 'danger', function () { return doAction('stop'); }));
      sec.appendChild(row2);
    } else {
      var row3 = el('div', 'btnrow');
      row3.appendChild(btn('Dừng ván', 'danger', function () { return doAction('stop'); }));
      sec.appendChild(row3);
    }
    sec.appendChild(el('h3', '', 'Người chơi'));
    sec.appendChild(playersList(st.players));
    sec.appendChild(el('h3', '', 'Chuỗi đã nối'));
    sec.appendChild(historyList(st.history));
    return sec;
  }

  function roomWaitView(st) {
    var sec = el('section', 'panel');
    sec.appendChild(el('h2', '', 'Phòng Nối Từ PvP'));
    sec.appendChild(el('p', '', '🔑 Mã phòng: ' + (st.room_code || '—')));
    sec.appendChild(el('p', 'muted', 'Chủ phòng: ' + (st.owner_name || '—')));
    sec.appendChild(el('h3', '', 'Người chơi'));
    sec.appendChild(playersList(st.players));
    var row = el('div', 'btnrow');
    row.appendChild(btn('▶️ Bắt đầu', 'primary', function () { return doAction('start_room'); }));
    row.appendChild(btn('Rời phòng', '', function () { return doAction('leave'); }));
    row.appendChild(btn('Hủy phòng', 'danger', function () { return doAction('stop'); }));
    sec.appendChild(row);
    return sec;
  }

  function menuView() {
    var sec = el('section', 'panel');
    sec.appendChild(el('h2', '', 'Nối Từ — chọn chế độ'));
    sec.appendChild(el('p', 'muted', 'Nối cụm 2–4 tiếng: tiếng đầu của cụm mới phải trùng tiếng cuối của cụm trước.'));
    var row = el('div', 'btnrow');
    row.appendChild(btn('🤖 Solo đấu Bot', 'primary', function () { return doAction('start_solo'); }));
    row.appendChild(btn('👥 Classic', '', function () { return doAction('start_classic'); }));
    row.appendChild(btn('⚡ Tốc độ 60s', '', function () { return doAction('start_quick'); }));
    row.appendChild(btn('🏠 Tạo phòng PvP', '', function () { return doAction('create_room'); }));
    row.appendChild(btn('🚪 Vào ván Classic', '', function () { return doAction('join_classic'); }));
    sec.appendChild(row);
    var row2 = el('div', 'row');
    var code = el('input');
    code.type = 'text';
    code.placeholder = 'Mã phòng (4 ký tự)…';
    code.autocomplete = 'off';
    row2.appendChild(code);
    row2.appendChild(btn('Vào phòng', '', function () {
      var v = code.value.trim().toUpperCase();
      if (!v) { S.toast('Nhập mã phòng trước'); return Promise.resolve(); }
      return doAction('join_room', [v]);
    }));
    sec.appendChild(row2);
    sec.appendChild(el('h3', '', 'Tra cứu & bảng xếp hạng'));
    var row3 = el('div', 'row');
    var term = el('input');
    term.type = 'text';
    term.placeholder = 'Tra nghĩa từ/cụm…';
    term.autocomplete = 'off';
    row3.appendChild(term);
    row3.appendChild(btn('Tra từ', '', function () {
      var v = term.value.trim();
      if (!v) { S.toast('Nhập từ cần tra'); return Promise.resolve(); }
      return doAction('check', [v]);
    }));
    sec.appendChild(row3);
    var row4 = el('div', 'btnrow');
    row4.appendChild(btn('🏆 Bảng xếp hạng', '', function () { return doAction('bxh'); }));
    row4.appendChild(btn('📚 Kho từ', '', function () { return doAction('words'); }));
    sec.appendChild(row4);
    sec.appendChild(el('h3', '', 'Quản trị (admin bot)'));
    var row5 = el('div', 'btnrow');
    row5.appendChild(btn('✅ Bật game', '', function () { return doAction('on'); }));
    row5.appendChild(btn('🚫 Tắt game', 'danger', function () { return doAction('off'); }));
    sec.appendChild(row5);
    return sec;
  }

  function render(st, text) {
    lastState = st;
    app.textContent = '';
    if (!st) {
      app.appendChild(el('p', 'loading', 'Đang tải game…'));
      return;
    }
    if (st.kind === 'ghepchu_busy') {
      var busy = el('section', 'panel');
      busy.appendChild(el('h2', '', 'Ghép Chữ đang chạy'));
      busy.appendChild(el('p', 'muted', 'Nhóm đang có ván Ghép Chữ trong chat — kết thúc ván đó rồi chơi Nối Từ lại.'));
      app.appendChild(busy);
      return;
    }
    if (st.kind === 'none') {
      app.appendChild(menuView());
    } else if (st.kind === 'room_waiting') {
      app.appendChild(roomWaitView(st));
    } else {
      app.appendChild(boardView(st));
    }
    var rb = resultBlock(text);
    if (rb) app.appendChild(rb);
  }

  async function poll() {
    try {
      var res = await S.fetchState();
      if (!res.ok) throw new Error(res.error || 'Không tải được trạng thái');
      var st = res.state;
      render(st, lastText);
    } catch (e) {
      S.toast(e.message || 'Không tải được trạng thái');
    }
  }

  S.fetchState()
    .then(function (res) { if (!res.ok) throw new Error(res.error || 'Không tải được game'); render(res.state, ''); })
    .catch(function (e) { S.toast(e.message || 'Không tải được game'); render(null); });
  S.startPolling(poll);
})();
