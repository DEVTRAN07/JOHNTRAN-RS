/* Tiến Lên Miền Nam — UI web (DESIGN.md §7/§8).
   Tạo/tham gia phòng, bài trên tay (chạm để chọn), đánh bài, bỏ lượt,
   tới lượt ai, thắng, ví tiền. Polling state 2s qua GameShell. */
(function () {
  'use strict';
  var S = window.GameShell;
  var root = document.getElementById('app');
  var walletEl = document.getElementById('wallet');
  var noticeEl = document.getElementById('notice');
  var selected = []; // code các lá đã chọn, vd ["3b","4b"]
  var lastSig = '';
  var lastRoomId = '';

  function fmt(n) {
    return String(n == null ? 0 : n).replace(/\B(?=(\d{3})+(?!\d))/g, '.');
  }

  function cardBtn(c, mini) {
    var b = document.createElement('button');
    b.type = 'button';
    b.className = 'pcard' + (c.red ? ' red' : '') + (mini ? ' mini' : '');
    b.setAttribute('data-code', c.code);
    var r = document.createElement('span'); r.className = 'r'; r.textContent = c.label.replace(/[♠♣♦♥]/, '');
    var s = document.createElement('span'); s.className = 's'; s.textContent = c.label.slice(-1);
    b.appendChild(r); b.appendChild(s);
    return b;
  }

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text != null) e.textContent = text;
    return e;
  }

  function doAction(action, args, btn) {
    if (btn) { btn.disabled = true; }
    S.apiAction(action, args || []).then(function (res) {
      if (!res.ok) { S.toast(res.error || 'Thao tác thất bại'); return; }
      // Đánh bài xong thì bỏ lựa chọn cũ (lá đã đánh không còn trên tay).
      if (action === 'play') { selected = []; }
      render(res.state, res.state.message || '');
    }).catch(function () {
      S.toast('Mạng lỗi, thử lại sau');
    }).finally(function () {
      if (btn) { btn.disabled = false; }
      S.pollOnce();
    });
  }

  function render(state, message) {
    if (!state) return;
    if (message) { noticeEl.textContent = message; }
    var w = state.wallet || {};
    walletEl.innerHTML = '';
    var b = el('b', 'num', fmt(w.coins) + ' xu');
    walletEl.appendChild(document.createTextNode((w.tierIcon || '') + ' ' + (w.tier || '') + ' · '));
    walletEl.appendChild(b);
    walletEl.appendChild(document.createTextNode(' · ' + (w.wins || 0) + ' thắng / ' + (w.games || 0) + ' ván'));

    var room = state.room;
    // Đổi ván (id khác) thì bỏ lựa chọn cũ.
    var rid = room ? room.id : '';
    if (rid !== lastRoomId) { lastRoomId = rid; selected = []; }
    // Chữ ký để khỏi vẽ lại khi poll không đổi; khi vẽ lại thì GIỮ
    // lựa chọn bài đang chọn (không reset selected).
    var sig = room ? JSON.stringify([room.id, room.status, room.turnUid, room.countdownSecs, room.lobbySecsLeft, room.turnSecsLeft, room.myHand, room.lastPlay, room.players]) : 'none';
    if (sig === lastSig && !message) return;
    lastSig = sig;
    root.innerHTML = '';

    if (!room) {
      var c0 = el('div', 'card center');
      c0.appendChild(el('h2', '', 'Chưa có bàn Tiến Lên'));
      c0.appendChild(el('p', 'muted', 'Mở bàn mới trong nhóm để chơi cùng mọi người (2–4 người, cược mặc định 5.000 xu).'));
      var go = el('button', 'primary', 'Mở bàn mới');
      go.onclick = function () { doAction('create', [], go); };
      c0.appendChild(go);
      var pr = el('button', '', 'Luyện với AI (admin)');
      pr.style.marginLeft = '8px';
      pr.onclick = function () { doAction('practice', [], pr); };
      c0.appendChild(pr);
      root.appendChild(c0);
      return;
    }

    if (room.status === 'finished') {
      var cf = el('div', 'card result');
      cf.appendChild(el('div', 'win', '🏆 ' + (room.winnerName || '—') + ' thắng ván!'));
      cf.appendChild(el('div', 'lose', '💸 ' + (room.loserName || '—') + ' về bét'));
      if (room.settlementText) {
        var pre = el('pre', 'settle', room.settlementText);
        cf.appendChild(pre);
      }
      var again = el('button', 'primary', 'Mở ván mới');
      again.style.marginTop = '12px';
      again.onclick = function () { doAction('create', [], again); };
      cf.appendChild(again);
      root.appendChild(cf);
      return;
    }

    // Thông tin bàn.
    var info = el('div', 'card');
    var h = el('h2', '', 'Bàn #' + room.id + (room.practice ? ' · Luyện tập' : ''));
    info.appendChild(h);
    var kv1 = el('div', 'kv');
    kv1.appendChild(el('span', 'muted', 'Cược / ván'));
    kv1.appendChild(el('b', 'num', fmt(room.bet) + ' xu'));
    info.appendChild(kv1);
    var kv2 = el('div', 'kv');
    kv2.appendChild(el('span', 'muted', 'Chủ phòng'));
    kv2.appendChild(el('b', '', room.ownerName || '—'));
    info.appendChild(kv2);
    if (room.status === 'waiting') {
      var kv3 = el('div', 'kv');
      kv3.appendChild(el('span', 'muted', 'Sảnh tự hủy sau'));
      kv3.appendChild(el('b', 'num', (room.lobbySecsLeft || 0) + 's'));
      info.appendChild(kv3);
      if (room.countdownSecs > 0) {
        var cd = el('p', '', '⏱️ Bắt đầu sau ' + room.countdownSecs + 's — chuẩn bị nhận bài!');
        info.appendChild(cd);
      }
    } else {
      var kv4 = el('div', 'kv');
      kv4.appendChild(el('span', 'muted', 'Tới lượt'));
      var turn = el('b', '', (room.turnName || '—') + (room.isTurn ? ' (bạn)' : ''));
      kv4.appendChild(turn);
      info.appendChild(kv4);
      if (room.isTurn) {
        var kv5 = el('div', 'kv');
        kv5.appendChild(el('span', 'muted', 'Hết lượt sau'));
        kv5.appendChild(el('b', 'num', (room.turnSecsLeft || 0) + 's'));
        info.appendChild(kv5);
      }
      if (room.lastPlay) {
        var lp = el('div', 'lastplay');
        lp.appendChild(document.createTextNode('🃏 ' + room.lastPlay.name + ' đánh ' + room.lastPlay.type + ': '));
        var lc = el('div', 'cards');
        room.lastPlay.cards.forEach(function (c) { lc.appendChild(cardBtn(c, true)); });
        lp.appendChild(lc);
        info.appendChild(lp);
      }
    }
    root.appendChild(info);

    // Người chơi.
    var pc = el('div', 'card');
    pc.appendChild(el('h2', '', 'Người chơi (' + room.players.length + '/4)'));
    var plist = el('div', 'players');
    room.players.forEach(function (p) {
      var row = el('div', 'player' + (p.uid === room.turnUid && room.status === 'playing' ? ' turn' : ''));
      var nm = el('span', 'nm', p.name + (p.ai ? ' (AI)' : ''));
      row.appendChild(nm);
      var st = el('span', 'st', '');
      if (room.status === 'waiting') st.textContent = p.uid === room.ownerId ? 'Chủ phòng' : 'Đã vào';
      else st.textContent = '🃏 ' + (p.handCount == null ? '?' : p.handCount) + ' lá' + ((room.passed || []).indexOf(p.uid) >= 0 ? ' · đã bỏ' : '');
      row.appendChild(st);
      plist.appendChild(row);
    });
    pc.appendChild(plist);
    root.appendChild(pc);

    // Nút theo trạng thái.
    var act = el('div', 'card');
    if (room.status === 'waiting') {
      if (!room.isPlayer) {
        var j = el('button', 'primary', 'Tham gia bàn');
        j.onclick = function () { doAction('join', [], j); };
        act.appendChild(j);
      } else {
        act.appendChild(el('p', 'muted', 'Bạn đã trong bàn. Chờ đủ người rồi chủ phòng bấm bắt đầu.'));
        if (room.isOwner && room.players.length >= 2) {
          var st2 = el('button', 'primary', 'Bắt đầu (đếm ngược 10s)');
          st2.onclick = function () { doAction('start', [], st2); };
          act.appendChild(st2);
        }
        var lv = el('button', '', 'Rời bàn');
        lv.style.marginLeft = '8px';
        lv.onclick = function () { doAction('leave', [], lv); };
        act.appendChild(lv);
      }
      if (room.isOwner) {
        var bet = el('div', 'row');
        bet.style.marginTop = '10px';
        var inp = document.createElement('input');
        inp.type = 'number'; inp.min = '1000'; inp.max = '10000000'; inp.step = '1000';
        inp.value = String(room.bet); inp.setAttribute('aria-label', 'Mức cược');
        bet.appendChild(inp);
        var sb = el('button', '', 'Đổi cược');
        sb.onclick = function () { doAction('bet', [inp.value], sb); };
        bet.appendChild(sb);
        act.appendChild(bet);
      }
    } else {
      if (!room.isPlayer) {
        act.appendChild(el('p', 'muted', 'Bạn đang xem ván này (không phải người chơi).'));
      } else if (room.isTurn) {
        act.appendChild(el('p', '', '🎯 Tới lượt bạn — chạm lá bài để chọn, rồi bấm Đánh bài.'));
      } else {
        act.appendChild(el('p', 'muted', 'Chờ ' + (room.turnName || '') + ' đánh…'));
      }
      if (room.isOwner) {
        var stop = el('button', 'danger', 'Hủy ván');
        stop.onclick = function () { doAction('stop', [], stop); };
        act.appendChild(stop);
      }
    }
    root.appendChild(act);

    // Bài trên tay.
    if (room.isPlayer && room.status === 'playing') {
      var hc = el('div', 'card');
      hc.appendChild(el('h2', '', 'Bài của bạn (' + room.myHand.length + ' lá)'));
      var hand = el('div', 'hand');
      room.myHand.forEach(function (c) {
        var b = cardBtn(c, false);
        b.disabled = !room.isTurn;
        if (selected.indexOf(c.code) >= 0) b.classList.add('sel');
        b.onclick = function () {
          var i = selected.indexOf(c.code);
          if (i >= 0) { selected.splice(i, 1); b.classList.remove('sel'); }
          else { selected.push(c.code); b.classList.add('sel'); }
          updatePlayBtn();
        };
        hand.appendChild(b);
      });
      hc.appendChild(hand);
      var row = el('div', 'row');
      var play = el('button', 'primary', 'Đánh bài');
      play.id = 'playBtn';
      play.disabled = true;
      play.onclick = function () {
        if (!selected.length) return;
        doAction('play', selected.slice(), play);
      };
      row.appendChild(play);
      var hint = el('button', '', 'Gợi ý');
      hint.onclick = function () { doAction('hint', [], hint); };
      row.appendChild(hint);
      var pass = el('button', '', 'Bỏ lượt');
      pass.onclick = function () { doAction('pass', [], pass); };
      row.appendChild(pass);
      hc.appendChild(row);
      hc.appendChild(el('p', 'muted', 'Mẹo: 3♠ đi trước ván đầu; chặt heo bằng đôi thông/tứ quý.'));
      root.appendChild(hc);
      updatePlayBtn();
    }
  }

  function updatePlayBtn() {
    var b = document.getElementById('playBtn');
    if (b) b.disabled = selected.length === 0;
  }

  S.onState = render;
  S.apiState().then(function (res) {
    if (!res.ok) { S.toast(res.error || 'Không tải được trạng thái'); return; }
    render(res.state, '');
    S.startPolling();
  }).catch(function () {
    S.toast('Không kết nối được máy chủ game');
  });
})();
