/* Game Caro web — DESIGN.md §7/§8.
   Bàn 16x16 chạm để đặt quân; polling 2s qua GameShell; tap phản hồi
   ngay (optimistic), lỗi thì toast + tải lại state. Tên người chơi chỉ
   gắn qua textContent (không innerHTML) để tránh XSS. */
(function () {
  'use strict';
  var shell = window.GameShell;
  var wantNew = false; // người chơi bấm "Ván mới" sau khi ván kết thúc
  var busy = false; // đang chờ 1 action trả về — chặn tap kép

  function el(tag, cls, text) {
    var n = document.createElement(tag);
    if (cls) n.className = cls;
    if (text !== undefined && text !== null) n.textContent = text;
    return n;
  }
  function btn(label, primary, onClick) {
    var b = el('button', primary ? 'primary' : '', label);
    b.addEventListener('click', onClick);
    return b;
  }
  function playerCard(p, turnSym) {
    var d = el('div', 'player' + (p && p.symbol === turnSym ? ' turn' : ''));
    if (!p) { d.appendChild(el('span', 'muted', 'Chưa có người chơi')); return d; }
    var s = el('span', 'sym ' + p.symbol.toLowerCase(), p.symbol + ' · ');
    var nm = el('span', 'nm', p.name + (p.kind === 'bot' ? ' (Bot AI)' : ''));
    d.appendChild(s);
    d.appendChild(nm);
    return d;
  }
  function winCells(board, sym) {
    var dirs = [[0, 1], [1, 0], [1, 1], [1, -1]];
    for (var i = 0; i < 256; i++) {
      if (board[i] !== sym) continue;
      var r = Math.floor(i / 16), c = i % 16;
      for (var k = 0; k < dirs.length; k++) {
        var dr = dirs[k][0], dc = dirs[k][1], cells = [i], ok = true;
        for (var o = 1; o < 5; o++) {
          var rr = r + dr * o, cc = c + dc * o;
          if (rr < 0 || rr > 15 || cc < 0 || cc > 15 || board[rr * 16 + cc] !== sym) { ok = false; break; }
          cells.push(rr * 16 + cc);
        }
        if (ok) return cells;
      }
    }
    return [];
  }
  function doAction(action, args, optimistic) {
    if (busy) return;
    busy = true;
    if (optimistic) optimistic();
    shell.apiAction(action, args).then(function (j) {
      if (!j.ok) throw new Error(j.error || 'Không thực hiện được');
      var state = j.state;
      busy = false;
      wantNew = false;
      shell.clearToast();
      render(state, shell.app);
    }).catch(function (e) {
      busy = false;
      shell.toast(e.message || 'Không thực hiện được');
      shell.pollOnce();
    });
  }
  function createView(app) {
    app.appendChild(el('h2', '', 'Tạo ván Caro mới'));
    app.appendChild(el('p', 'muted', 'Bàn 16×16 · 5 quân liên tiếp thắng · mỗi lượt 60 giây.'));
    var row = el('div', 'row');
    row.appendChild(btn('Solo · cầm X (đi trước)', true, function () { doAction('new_solo', ['X', 'truoc']); }));
    row.appendChild(btn('Solo · cầm O (Bot đi trước)', false, function () { doAction('new_solo', ['O', 'sau']); }));
    app.appendChild(row);
    var row2 = el('div', 'row');
    row2.appendChild(btn('PvP · tạo phòng cầm X', false, function () { doAction('new_pvp', ['X']); }));
    row2.appendChild(btn('PvP · tạo phòng cầm O', false, function () { doAction('new_pvp', ['O']); }));
    app.appendChild(row2);
    app.appendChild(el('p', 'muted small', 'PvP: người khác gõ /caro trong nhóm rồi bấm link để vào phòng.'));
  }
  function render(state, app) {
    app.innerHTML = '';
    if (!state || state.status === 'none' || (state.status === 'ended' && wantNew)) {
      createView(app);
      return;
    }
    var players = state.players || [null, null];
    var me = state.me || null;
    var myTurn = state.status === 'active' && me && me === state.turn;
    var px = players[0], po = players[1];
    app.appendChild(el('h2', '', state.mode === 'solo' ? 'Caro · Solo đấu AI' : 'Caro · PvP'));
    var plist = el('div', 'players');
    plist.appendChild(playerCard(px, state.status === 'active' ? state.turn : null));
    plist.appendChild(playerCard(po, state.status === 'active' ? state.turn : null));
    app.appendChild(plist);
    var st = el('p', 'status');
    if (state.status === 'waiting') {
      st.appendChild(document.createTextNode('⏳ Đang chờ người chơi thứ hai tham gia…'));
      if (me) {
        var row = el('div', 'row');
        row.appendChild(btn('Hủy phòng', false, function () { doAction('leave', []); }));
        app.appendChild(st);
        app.appendChild(row);
        app.appendChild(el('p', 'muted small', 'Người khác gõ /caro trong nhóm rồi bấm link để vào. Phòng tự hủy sau 5 phút.'));
        return;
      }
      var rowJ = el('div', 'row');
      rowJ.appendChild(btn('Tham gia phòng', true, function () { doAction('join', []); }));
      app.appendChild(st);
      app.appendChild(rowJ);
      return;
    }
    if (state.status === 'ended') {
      var winName = '';
      if (state.winner) {
        var wp = state.winner === 'X' ? px : po;
        winName = wp ? wp.name : state.winner;
        st.innerHTML = '';
        st.appendChild(document.createTextNode(state.draw ? '🤝 Ván hòa!' : '🏆 ' + winName + ' thắng!'));
      } else {
        st.appendChild(document.createTextNode('🤝 Ván hòa!'));
      }
      app.appendChild(st);
    } else {
      st.appendChild(document.createTextNode(
        myTurn ? '🎯 Tới lượt bạn!' : ('⏳ Lượt ' + state.turn + ': ' + (state.turn_name || ''))));
      app.appendChild(st);
    }
    var wins = (state.status === 'ended' && state.winner) ? winCells(state.board, state.winner) : [];
    var board = el('div', 'board');
    for (var i = 0; i < 256; i++) {
      (function (idx) {
        var v = state.board[idx];
        var c = el('button', 'cell' + (v === 'X' ? ' x' : v === 'O' ? ' o' : '') + (wins.indexOf(idx) >= 0 ? ' win' : '') + (state.status === 'active' && myTurn && !v ? ' playable' : ''), v || '');
        c.type = 'button';
        c.setAttribute('aria-label', 'Ô ' + (idx + 1));
        if (state.status !== 'active' || !myTurn || v) {
          c.disabled = true;
        } else {
          c.addEventListener('click', function () {
            doAction('move', [String(idx + 1)], function () {
              c.textContent = me;
              c.classList.add(me === 'X' ? 'x' : 'o');
              c.disabled = true;
            });
          });
        }
        board.appendChild(c);
      })(i);
    }
    app.appendChild(board);
    app.appendChild(el('p', 'muted small', 'Nước đi: ' + state.moves + ' · X đi trước · 5 quân liên tiếp thắng.'));
    var rowA = el('div', 'row');
    if (state.status === 'active' && me) {
      rowA.appendChild(btn('Đầu hàng', false, function () { doAction('resign', []); }));
      rowA.appendChild(btn('Rời phòng', false, function () { doAction('leave', []); }));
    }
    if (state.status === 'ended') {
      rowA.appendChild(btn('Ván mới', true, function () { wantNew = true; render(state, app); }));
    }
    if (rowA.children.length) app.appendChild(rowA);
  }
  window.GameUI = { render: render };
  shell.pollOnce();
  shell.startPolling();
})();
