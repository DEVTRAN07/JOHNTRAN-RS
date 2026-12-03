/* Tu Tiên web (DESIGN §7/§8): hub hoso + EXP bar + nhóm hành động theo
   đúng subcommand /tt; PK chọn đối thủ từ danh sách người chơi trong
   nhóm; BXH dạng bảng. Mọi action đi qua cùng engine handle() như chat. */
(function () {
  'use strict';
  var S = window.GameShell;
  var hubEl = document.getElementById('hub');
  var resultEl = document.getElementById('result');
  var resultBody = document.getElementById('result-body');
  var players = [];
  var myUid = '';
  var myName = '';

  var GROUPS = [
    { title: 'Hàng ngày', actions: [
      { a: 'diemdanh', label: 'Điểm danh' },
      { a: 'luyen', label: 'Luyện đan' },
      { a: 'duc', label: 'Đúc khí' },
      { a: 'an', label: 'Ăn đan' },
      { a: 'va', label: 'Vượt ải' },
      { a: 'van', label: 'Vận khí' },
      { a: 'tinhtoa', label: 'Tịnh tọa' },
      { a: 'dk', label: 'Độ kiếp' }
    ]},
    { title: 'Chiến đấu', actions: [
      { a: 'pb', label: 'Phó bản' },
      { a: 'thap', label: 'Vạn Ma Tháp' },
      { a: 'sanboss', label: 'Săn boss' },
      { a: 'boss', label: 'Xem boss' },
      { a: 'pk', label: 'PK', pick: 'player', pickLabel: 'Chọn đối thủ' }
    ]},
    { title: 'Tu luyện', actions: [
      { a: 'hoso', label: 'Hồ sơ' },
      { a: 'linhcan', label: 'Linh căn' },
      { a: 'daohieu', label: 'Đổi đạo hiệu', input: 'ten', inputLabel: 'Đạo hiệu mới (tối đa 12 ký tự)' },
      { a: 'ch', label: 'Cường hóa' },
      { a: 'pet', label: 'Linh thú' }
    ]},
    { title: 'Túi & chợ', actions: [
      { a: 'tui', label: 'Túi đồ' },
      { a: 'mac', label: 'Mặc đồ', input: 'ten', inputLabel: 'Tên/mã vật phẩm' },
      { a: 'ban', label: 'Bán đồ', input: 'ten', inputLabel: 'Tên/mã vật phẩm' },
      { a: 'trade', label: 'Giao dịch', pick: 'player', pickLabel: 'Chọn người nhận', input: 'ten', inputLabel: 'Mã vật phẩm/lt + số lượng (vd: kiem_sat 1)' },
      { a: 'shop', label: 'Xem cửa hàng' },
      { a: 'shop-mua', label: 'Mua đồ', input: 'ten', inputLabel: 'Tên/mã + số lượng (vd: Tụ Khí Đan 2)' },
      { a: 'choden', label: 'Chợ đen' }
    ]},
    { title: 'Tông môn & khác', actions: [
      { a: 'tm', label: 'Tông môn' },
      { a: 'cp', label: 'Kết đạo lữ', pick: 'player', pickLabel: 'Chọn đạo lữ' },
      { a: 'soi', label: 'Soi người', pick: 'player', pickLabel: 'Chọn người soi' },
      { a: 'bxh', label: 'BXH lực chiến', pick: 'bxh', pickLabel: 'Bảng' },
      { a: 'hd', label: 'Cẩm nang' }
    ]}
  ];

  function el(tag, cls, text) {
    var e = document.createElement(tag);
    if (cls) e.className = cls;
    if (text !== undefined && text !== null) e.textContent = text;
    return e;
  }

  function fmt(n) {
    if (typeof n !== 'number') return String(n == null ? '' : n);
    return n.toLocaleString('vi-VN');
  }

  function row(k, v) {
    var r = el('div', 'row');
    r.appendChild(el('span', 'k', k));
    var val = el('span', 'v num', '');
    val.textContent = v;
    r.appendChild(val);
    return r;
  }

  // Vẽ 1 spec Tu Tiên (title/subtitle/rows/lines/data) như card chat.
  function renderSpec(spec) {
    resultEl.style.display = '';
    resultBody.innerHTML = '';
    var h = el('h2', '', spec.title || 'Tu Tiên');
    resultBody.appendChild(h);
    if (spec.subtitle) resultBody.appendChild(el('p', 'muted', spec.subtitle));
    (spec.rows || []).forEach(function (r) {
      resultBody.appendChild(row(r.label || '', r.value || ''));
    });
    var lines = spec.lines || [];
    if (spec.kind === 'bxh' && spec.data && spec.data.entries) {
      renderBxh(spec.data);
    } else if (lines.length) {
      var div = el('div', 'result', '');
      div.textContent = lines.join('\n');
      resultBody.appendChild(div);
    }
    if (spec.caption && !lines.length && !(spec.rows || []).length) {
      var cap = el('div', 'result', '');
      cap.textContent = spec.caption;
      resultBody.appendChild(cap);
    }
    resultEl.scrollIntoView({ behavior: 'auto', block: 'start' });
  }

  function renderBxh(data) {
    var t = el('table', 'bxh');
    var head = document.createElement('tr');
    ['#', 'Đạo hữu', ''].forEach(function (h, i) {
      var th = el('th', i === 2 ? 'n' : '', h);
      head.appendChild(th);
    });
    t.appendChild(head);
    (data.entries || []).forEach(function (e) {
      // Entries BXH không mang uid — so hạng "của bạn" theo tên hồ sơ.
      var tr = el('tr', e.name === myName ? 'me' : '');
      tr.appendChild(el('td', 'num', String(e.rank)));
      tr.appendChild(el('td', '', e.name));
      tr.appendChild(el('td', 'n num', e.value));
      t.appendChild(tr);
    });
    resultBody.appendChild(t);
    if (data.me_rank) {
      resultBody.appendChild(el('p', 'muted', 'Hạng của bạn: ' + data.me_rank));
    }
  }

  function renderHub(st) {
    hubEl.innerHTML = '';
    var h = st.hoso;
    if (!st.joined) {
      hubEl.appendChild(el('h2', '', 'Chưa nhập tiên giới'));
      hubEl.appendChild(el('p', 'muted', 'Bạn chưa có hồ sơ Tu Tiên trong nhóm này. Bấm tham gia để bắt đầu tu luyện — cấp, đồ và tông môn giữ nguyên khi chơi lại.'));
      var joinBtn = el('button', 'primary', 'Tham gia Tu Tiên');
      S.bindAction(joinBtn, 'join', null, function (j) { renderSpec(j.spec); refreshState(); });
      hubEl.appendChild(joinBtn);
      return;
    }
    hubEl.appendChild(el('h2', '', 'Hồ sơ đạo hữu'));
    hubEl.appendChild(row('Đạo hữu', h.name || ''));
    hubEl.appendChild(row('Cảnh giới', (h.realm || '') + (h.tier ? ' tầng ' + h.tier : '')));
    hubEl.appendChild(row('Linh căn', h.linh_can || ''));
    hubEl.appendChild(row('Đạo hiệu', h.dao_hieu || ''));
    hubEl.appendChild(row('Linh Thạch', fmt(h.linh_thach) + ' 💎'));
    hubEl.appendChild(row('Lực chiến', fmt(h.luc_chien)));
    hubEl.appendChild(row('Vũ khí', h.weapon || ''));
    hubEl.appendChild(row('Tông môn', h.sect || ''));
    hubEl.appendChild(row('Đạo lữ', h.partner || ''));
    var exp = el('div', '', '');
    exp.appendChild(el('p', 'muted', 'EXP ' + fmt(h.exp) + '/' + fmt(h.exp_max)));
    var bar = el('div', 'expbar');
    var fill = el('i', '', '');
    var pct = h.exp_max > 0 ? Math.min(100, (h.exp / h.exp_max) * 100) : 0;
    fill.style.width = pct + '%';
    bar.appendChild(fill);
    exp.appendChild(bar);
    hubEl.appendChild(exp);
    var outBtn = el('button', 'danger', 'Rời tiên giới');
    outBtn.style.marginTop = '10px';
    outBtn.addEventListener('click', function () {
      if (!window.confirm('Rời tiên giới sẽ xóa hồ sơ Tu Tiên của bạn trong nhóm này. Chắc chắn?')) return;
      S.action('out', []).then(function (j) { renderSpec(j.spec); refreshState(); })
        .catch(function (e) { S.toast(e.message || 'Lỗi mạng, thử lại sau.'); });
    });
    hubEl.appendChild(outBtn);
    var stLine = 'Trạng thái: ' + (st.game_on ? 'ĐANG MỞ' : 'ĐANG TẮT')
      + ' · Boss tự động: ' + (st.boss_auto ? 'BẬT' : 'TẮT')
      + ' · Đại chiến: ' + (st.tm_auto ? 'BẬT' : 'TẮT')
      + ' · ' + (st.players ? st.players.length : 0) + ' đạo hữu trong nhóm';
    hubEl.appendChild(el('p', 'muted', stLine));
  }

  function playerOptions(select, withMe) {
    select.innerHTML = '';
    players.forEach(function (p) {
      if (!withMe && p.uid === myUid) return;
      var o = document.createElement('option');
      o.value = p.uid;
      o.textContent = p.name + ' (LC ' + fmt(p.lc) + ')';
      select.appendChild(o);
    });
    if (!select.options.length) {
      var o = document.createElement('option');
      o.value = '';
      o.textContent = 'Chưa có ai khác trong nhóm';
      select.appendChild(o);
    }
  }

  function buildActions() {
    var host = document.getElementById('actions');
    GROUPS.forEach(function (g) {
      var card = el('div', 'card');
      card.appendChild(el('h2', '', g.title));
      var grid = el('div', 'grid');
      g.actions.forEach(function (a) {
        var cell = el('div', '', '');
        var btn = el('button', '', a.label);
        var getArgs = null;
        var sel = null;
        var inp = null;
        if (a.pick === 'player') {
          sel = document.createElement('select');
          sel.setAttribute('aria-label', a.pickLabel);
          // Đánh dấu select chọn người để refresh danh sách không đụng
          // select BXH (giá trị lc/lt/vip).
          sel.dataset.pp = a.a === 'soi' ? 'me' : 'others';
          cell.appendChild(sel);
          playerOptions(sel, a.a === 'soi');
        } else if (a.pick === 'bxh') {
          var selB = document.createElement('select');
          selB.setAttribute('aria-label', a.pickLabel);
          [['lc', 'Lực chiến'], ['lt', 'Linh Thạch'], ['vip', 'Đạo hạnh']].forEach(function (kv) {
            var o = document.createElement('option');
            o.value = kv[0];
            o.textContent = kv[1];
            selB.appendChild(o);
          });
          cell.appendChild(selB);
          getArgs = function () { return [selB.value]; };
        }
        if (a.input) {
          inp = document.createElement('input');
          inp.setAttribute('placeholder', a.inputLabel);
          inp.setAttribute('aria-label', a.inputLabel);
          cell.appendChild(inp);
        }
        if (sel && inp) {
          // trade: [uid người nhận, mã đồ/lt, số lượng?]
          getArgs = function () {
            var v = sel.value;
            if (!v) throw new Error('Chưa chọn người.');
            var t = inp.value.trim();
            if (!t) throw new Error('Chưa ghi vật phẩm.');
            return [v].concat(t.split(/\s+/));
          };
        } else if (sel) {
          getArgs = function () {
            var v = sel.value;
            if (!v) throw new Error('Chưa chọn người.');
            return [v];
          };
        } else if (inp) {
          if (a.a === 'shop-mua') {
            getArgs = function () {
              var v = inp.value.trim();
              if (!v) throw new Error('Chưa ghi tên đồ.');
              return ['mua'].concat(v.split(/\s+/));
            };
          } else {
            getArgs = function () {
              var v = inp.value.trim();
              if (!v) throw new Error('Chưa nhập nội dung.');
              return [v];
            };
          }
        }
        cell.appendChild(btn);
        var actionName = a.a === 'shop-mua' ? 'shop' : a.a;
        S.bindAction(btn, actionName, getArgs, function (j) {
          renderSpec(j.spec);
          refreshState(true);
        });
        grid.appendChild(cell);
      });
      card.appendChild(grid);
      host.appendChild(card);
    });
  }

  function refreshState(keepResult) {
    return S.state().then(function (j) {
      var st = j.state || {};
      players = st.players || [];
      myUid = st.uid || '';
      myName = (st.hoso && st.hoso.name) || '';
      renderHub(st);
      if (!keepResult) {
        // Cập nhật lại select chọn người sau khi có danh sách mới
        // (chỉ select có data-pp; select BXH giữ nguyên).
        document.querySelectorAll('#actions select[data-pp]').forEach(function (sel) {
          var cur = sel.value;
          playerOptions(sel, sel.dataset.pp === 'me');
          if (cur) sel.value = cur;
        });
      }
    }).catch(function (e) {
      S.toast(e.message || 'Không tải được hồ sơ.');
    });
  }

  buildActions();
  refreshState();
  S.startPolling(function () { refreshState(true); }, 15000);
})();
