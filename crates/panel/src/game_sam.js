// Sâm Lốc trên web (§8 DESIGN.md) — sảnh, bàn chơi, kết thúc.
// Luật + state lấy từ engine Rust qua /game/api/sam/*; trang chỉ vẽ UI.
// Tap chọn bài → đánh ngay (optimistic), lỗi → toast + vẽ lại theo server.
(function () {
  "use strict";
  var S = window.GameShell;
  var app = document.getElementById("app");
  var selected = {}; // code -> true
  var myName = "";
  try { myName = window.localStorage.getItem("jt_game_name") || ""; } catch (e) {}

  function cardHtml(c, selectable) {
    var red = (c.suit === "r" || c.suit === "c");
    var cls = "pcard" + (red ? " red" : "") + (selected[c.code] ? " sel" : "");
    var rank = c.label.replace(/[♠♣♦♥]/g, "");
    var suit = c.label.replace(/[^♠♣♦♥]/g, "");
    return '<button type="button" class="' + cls + '" data-code="' + S.esc(c.code) + '"' +
      (selectable ? "" : " disabled") + '><span>' + S.esc(rank) +
      '</span><span class="suit">' + S.esc(suit) + "</span></button>";
  }

  function doAction(action, args, onOk) {
    return S.api(action, args, myName).then(function (res) {
      if (res && res.ok) {
        if (res.message) S.toast(res.message);
        render(res.state);
        if (onOk) onOk(res.state);
      } else if (res && res.error) {
        S.toast(res.error, true);
        if (res.state) render(res.state);
      } else {
        S.toast("Lỗi kết nối, thử lại sau.", true);
      }
    }).catch(function () { S.toast("Lỗi kết nối, thử lại sau.", true); });
  }

  function lobbyHtml(st) {
    var coins = st ? st.coins : 0;
    return '<h1>SÂM LỐC</h1><p class="sub">Chơi trên web — bàn chung của nhóm. ' +
      'Ví của bạn: <span class="coins">' + coins + " xu</span></p>" +
      '<div class="card"><label for="nm">Tên hiển thị trong bàn</label>' +
      '<input id="nm" type="text" maxlength="40" placeholder="Tên của bạn" value="' + S.esc(myName) + '">' +
      '<div class="row" style="margin-top:10px">' +
      '<button type="button" class="primary" id="btn-go">Mở bàn mới</button></div>' +
      '<label for="code">Vào bàn có sẵn (mã 5 số)</label>' +
      '<div class="row"><input id="code" type="text" inputmode="numeric" maxlength="5" placeholder="VD 12345" style="flex:1">' +
      '<button type="button" id="btn-join">Vào bàn</button></div></div>' +
      '<div class="card flat"><h2>Luật nhanh</h2><p>2–4 người, 10 lá mỗi người. ' +
      "Báo Sâm, chặt 2, tới trắng — như trong nhóm. Cược mặc định 300 xu/ván.</p>" +
      "<p>Mở bàn xong gửi mã cho bạn bè: họ gõ /sam trong nhóm rồi nhập mã này.</p></div>";
  }

  function playersHtml(room) {
    var items = room.players.map(function (p) {
      var tags = [];
      if (p.uid === room.owner_id) tags.push('<span class="badge muted">Chủ bàn</span>');
      if (room.status === "playing" && p.uid === room.turn_uid) tags.push('<span class="badge">Tới lượt</span>');
      if (room.passed && room.passed.indexOf(p.uid) >= 0) tags.push('<span class="badge muted">Đã bỏ lượt</span>');
      if (room.status === "finished") tags.push('<span class="badge gold">Hạng ' + p.place + "</span>");
      return "<li><span>" + S.esc(p.name) + " <span class=\"sub\">" + S.esc(p.uid.slice(0, 6)) +
        "…</span></span><span>" + p.handCount + " lá " + tags.join(" ") + "</span></li>";
    }).join("");
    return '<ul class="players">' + items + "</ul>";
  }

  function roomHtml(st) {
    var room = st.room;
    var h = '<div class="topbar"><h1>SÂM LỐC #' + S.esc(room.id) + "</h1>" +
      '<span class="coins">' + st.coins + " xu</span></div>";
    if (room.status === "waiting") {
      h += '<p class="sub">Sảnh chờ — cược ' + room.stake + " xu/ván. Mã bàn: <b class=\"mono\">" + S.esc(room.id) + "</b></p>";
      h += '<div class="card"><h2>Người chơi (' + room.players.length + "/4)</h2>" + playersHtml(room) + "</div>";
      h += '<div class="row"><button type="button" class="primary" id="btn-start"' + (st.is_owner ? "" : " disabled") + ">Bắt đầu</button>" +
        '<button type="button" id="btn-leave">Rời bàn</button>' +
        (st.is_owner ? '<button type="button" class="danger" id="btn-stop">Hủy bàn</button>' : "") + "</div>";
      h += '<div class="card flat"><label for="cuoc">Đổi cược (100 – 1.000.000 xu)</label>' +
        '<div class="row"><input id="cuoc" type="number" min="100" max="1000000" value="' + room.stake + '" style="flex:1">' +
        '<button type="button" id="btn-cuoc">Đổi cược</button></div></div>';
      return h;
    }
    if (room.status === "finished") {
      var win = null, last = null;
      room.results.forEach(function (r) { if (r.place === 1) win = r; if (r.place === room.results.length) last = r; });
      h += '<div class="card"><p class="result-win">🏆 ' + S.esc(win ? win.name : "?") + " thắng ván này</p>";
      if (last) h += '<p class="result-lose">Về bét: ' + S.esc(last.name) + " (còn " + last.left + " lá)</p>";
      if (room.settlement) {
        h += "<h2>Quyết toán (" + room.settlement.stake + " xu/ván)</h2>" +
          '<table class="settle">' + room.settlement.net.map(function (n) {
            var cls = n.amount > 0 ? "pos" : (n.amount < 0 ? "neg" : "");
            var txt = (n.amount > 0 ? "+" : "") + n.amount + " xu";
            return "<tr><td>" + S.esc(n.name) + '</td><td class="num ' + cls + '">' + txt + "</td></tr>";
          }).join("") + "</table>";
      }
      h += '<div class="row" style="margin-top:12px"><button type="button" class="primary" id="btn-new">Ván mới</button></div></div>';
      h += '<div class="card flat"><h2>Kết quả</h2>' + playersHtml(room) + "</div>";
      return h;
    }
    // playing
    var turnName = room.turn_uid === st.me ? "bạn" : room.turn_name;
    var secs = room.turn_deadline_ms ? Math.max(0, Math.ceil((room.turn_deadline_ms - Date.now()) / 1000)) : 0;
    if (st.is_turn) h += '<div class="turn-banner">🎯 Tới lượt bạn — còn ' + secs + " giây</div>";
    else h += '<p class="sub">Tới lượt <b>' + S.esc(turnName) + "</b>" + (secs ? " — còn " + secs + " giây" : "") + "</p>";
    if (room.countdown_secs) h += '<p class="sub">Bắt đầu sau ' + room.countdown_secs + " giây…</p>";
    if (room.last_play) {
      h += '<div class="card"><div class="sub">' + S.esc(room.last_play.name) + " đánh " +
        S.esc(room.last_play.kind || "") + ":</div><div class=\"lastplay\">" +
        room.last_play.cards.map(function (c) { return cardHtml(c, false); }).join("") + "</div></div>";
    }
    if (room.sam_status && room.sam_status !== "none" && room.sam_caller) {
      h += '<p><span class="badge gold">Báo Sâm: ' + S.esc(room.sam_caller.name) + "</span></p>";
    }
    if (room.white_hand) {
      h += '<p><span class="badge green">Tới trắng: ' + S.esc(room.white_hand.name) + " — " + S.esc(room.white_hand.kind) + "</span></p>";
    }
    h += '<div class="card"><h2>Bài của bạn (' + st.my_hand.length + ' lá)</h2><div class="hand">' +
      st.my_hand.map(function (c) { return cardHtml(c, st.is_turn); }).join("") + "</div>";
    if (st.is_player) {
      h += '<div class="row"><button type="button" class="primary" id="btn-play">Đánh bài đã chọn</button>' +
        '<button type="button" id="btn-pass">Bỏ lượt</button>' +
        '<button type="button" id="btn-baosam">Báo Sâm</button></div>';
    }
    h += "</div>";
    h += '<div class="card flat"><h2>Người chơi</h2>' + playersHtml(room) +
      '<div class="row" style="margin-top:10px"><button type="button" id="btn-leave2">Rời bàn</button></div></div>';
    return h;
  }

  function render(st) {
    if (!st) return;
    selected = {};
    app.innerHTML = st.room ? roomHtml(st) : lobbyHtml(st);
    bind(st);
  }

  function bind(st) {
    var q = function (id) { return document.getElementById(id); };
    var nm = q("nm");
    if (nm) nm.addEventListener("change", function () {
      myName = nm.value.trim().slice(0, 40);
      try { window.localStorage.setItem("jt_game_name", myName); } catch (e) {}
    });
    var go = q("btn-go"); if (go) go.addEventListener("click", function () { doAction("go", []); });
    var join = q("btn-join");
    if (join) join.addEventListener("click", function () {
      var code = (q("code") || {}).value || "";
      if (!code.trim()) { S.toast("Nhập mã bàn 5 số.", true); return; }
      doAction("join", [code.trim()]);
    });
    var start = q("btn-start"); if (start) start.addEventListener("click", function () { doAction("start", []); });
    var leave = q("btn-leave"); if (leave) leave.addEventListener("click", function () { doAction("leave", []); });
    var leave2 = q("btn-leave2"); if (leave2) leave2.addEventListener("click", function () { doAction("leave", []); });
    var stop = q("btn-stop"); if (stop) stop.addEventListener("click", function () { doAction("stop", []); });
    var cuoc = q("btn-cuoc");
    if (cuoc) cuoc.addEventListener("click", function () {
      var v = (q("cuoc") || {}).value || "";
      doAction("cuoc", [String(v)]);
    });
    var nw = q("btn-new"); if (nw) nw.addEventListener("click", function () { doAction("go", []); });
    var play = q("btn-play");
    if (play) play.addEventListener("click", function () {
      var codes = Object.keys(selected);
      if (!codes.length) { S.toast("Chạm để chọn bài rồi bấm Đánh.", true); return; }
      doAction("play", codes);
    });
    var pass = q("btn-pass"); if (pass) pass.addEventListener("click", function () { doAction("pass", []); });
    var bao = q("btn-baosam"); if (bao) bao.addEventListener("click", function () { doAction("baosam", []); });
    app.querySelectorAll(".pcard[data-code]").forEach(function (el) {
      el.addEventListener("click", function () {
        var code = el.getAttribute("data-code");
        if (selected[code]) delete selected[code]; else selected[code] = true;
        el.classList.toggle("sel", !!selected[code]);
        el.style.transform = selected[code] ? "translateY(-6px)" : "";
      });
    });
  }

  S.fetchState().then(function (res) {
    if (res && res.ok) {
      render(res.state);
      S.startPolling(render, 2000);
    } else if (res && res.error) {
      S.toast(res.error, true);
    } else {
      S.toast("Không tải được bàn, thử tải lại trang.", true);
    }
  }).catch(function () { S.toast("Không tải được bàn, thử tải lại trang.", true); });
})();
