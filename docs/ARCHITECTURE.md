# Sơ đồ cấu trúc — Bot Zalo JOHNTRAN bản Rust thuần

> Tài liệu thiết kế dành riêng cho Rust. Mục tiêu: chuyển HOÀN TOÀN sang Rust,
> đủ 64 lệnh, **không đổi tên/bỏ/gộp lệnh nào**, card Canvas giữ nguyên y hệt,
> mọi phản hồi giữ nguyên nội dung/format như bản JS, chạy mượt.
> Repo đích: DEVTRAN07/JOHNTRAN-JS (làm tại chỗ, không tạo bot/repo mới).
> Ngày viết: 2026-11-25. Trạng thái lúc viết: main b7d6edb, 745 file .js / 40 file .rs.

## 1. Nguyên tắc thiết kế

1. **Một workspace Cargo duy nhất**, chia crate theo miền (domain), không chia theo file JS cũ.
2. **Lệnh là dữ liệu, không phải file rời**: 64 lệnh gom theo nhóm chức năng trong
   `jt-commands`, mỗi lệnh là một module/hàm có cùng `name`, `aliases`, `role`,
   `description` như bản JS.
3. **Hành vi giữ nguyên 100%**: cùng prefix `/`, cùng alias (`tt`, `uid`, `lrc`,
   `tts`, `gai`, `nt`, `rs`, `up`...), cùng role 0/1/2, cùng câu trả lời.
4. **Canvas là hợp đồng hình ảnh**: menu/card/stats/jobs/welcome render ra hình
   y hệt bản JS (cùng theme, layout, font, vị trí). Chỉ đổi code vẽ từ node-canvas
   sang crate Rust, không đổi mẫu vẽ.
5. **Không có `unwrap()` trên đường nóng**: mọi lỗi I/O, API, parse đều trả
   `Result` và log, bot không chết vì một tin nhắn lỗi.
6. **Async toàn bộ** (tokio): listen, gửi tin, gọi API, ghi store đều không chặn nhau.

## 2. Sơ đồ luồng tổng thể

```
                         ┌─────────────────────┐
                         │   Zalo (WS + API)   │
                         └────────┬────────────┘
                                  │ ListenerEvent
                         ┌────────▼────────────┐
                         │  apps/john-tran     │
                         │  main.rs + listen   │
                         │  - reconnect jitter │
                         │  - watchdog 30s     │
                         │  - dedup cliMsgId   │
                         │  - replay old msgs  │
                         └────────┬────────────┘
                                  │ Message đã lọc
              ┌───────────────────┼───────────────────┐
              ▼                   ▼                   ▼
   ┌──────────────────┐ ┌──────────────────┐ ┌──────────────────┐
   │ jt-cache         │ │ jt-anti          │ │ jt-games         │
   │ message-cache    │ │ pipeline anti    │ │ caro/noitu/sam/  │
   │ lưu 50k tin để   │ │ kiểm tra tin vi  │ │ tlmn: state theo │
   │ delmsg/antirecall│ │ phạm trước game  │ │ nhóm, theo lượt  │
   └──────────────────┘ └──────────────────┘ └──────────────────┘
                                  │
                         ┌────────▼────────────┐
                         │  jt-router          │
                         │  prefix → alias →   │
                         │  role 0/1/2 →       │
                         │  cooldown → command │
                         └────────┬────────────┘
                                  │
              ┌───────────────────┼───────────────────┐
              ▼                   ▼                   ▼
   ┌──────────────────┐ ┌──────────────────┐ ┌──────────────────┐
   │ jt-commands      │ │ jt-canvas        │ │ jt-music/media   │
   │ 64 lệnh theo nhóm│ │ menu/card/stats/ │ │ scl/lyric/noi +  │
   │ admin/anti/media │ │ jobs/welcome     │ │ tiktok/getvd/... │
   │ /music/fun/system│ │ (hình y hệt JS)  │ │ tải media        │
   └────────┬─────────┘ └────────┬─────────┘ └────────┬─────────┘
            │                    │                    │
            └────────────────────┼────────────────────┘
                                 ▼
                    ┌────────────────────────┐
                    │ jt-zalo send_message / │
                    │ upload_attachment      │
                    └────────────────────────┘

   Dịch vụ nền (chạy song song):
   - jt-store  : Supabase PostgREST (bot_threads/bot_users/bot_metrics/bot_stats)
   - autosend  : scheduler gửi tin theo giờ cho nhóm đã bật
   - topchat   : đếm tin theo user/ngày, reset 0h
   - panel     : health server /health + /qr, bridge cho panel web
```

## 3. Thuật toán chính (giữ nguyên logic JS, viết lại bằng Rust)

### 3.1 Login — `jt-zalo/src/login.rs`
```
1. Đọc account.json + cookie.json (nếu có) → login bằng cookie.
2. Cookie fail → login QR, tối đa 8 lần, backoff giữa các lần.
   - QR base64 → lưu qr.png + phục vụ qua /qr của health server.
   - Lấy imei từ kết quả QR (GotLoginInfo); nếu không có thì sinh bằng generate_zalo_uuid.
3. Login thành công → lưu lại account.json + cookie.json, ghi BotStats/login-state vào store.
4. Hỗ trợ đọc cookie từ biến môi trường (parseCookieFromEnv) như bản JS.
```

### 3.2 Listen — `apps/john-tran/src/listen.rs`
```
1. Mở WebSocket listen, nhận ListenerEvent.
2. Dedup theo cliMsgId (giữ tối đa 1000 id gần nhất).
3. Replay old_messages: chỉ replay tin có timestamp mới hơn lần chạy trước.
4. Watchdog mỗi 30s: nếu quá lâu không có event thì cảnh báo (không đợi có event mới kiểm tra).
5. Mất kết nối → reconnect 5s → 60s, cộng jitter 15%; 3 lần fail liên tiếp → thoát mã 2 (để Render restart).
6. Mọi tin đến: ghi vào jt-cache (cho delmsg/antirecall/undo), cộng bộ đếm topchat,
   ghi bản ghi cho panel (schedulePanelIncomingRecord).
7. Nhóm mặc định TẮT bot: chỉ nhóm nào đã `/bot on` mới xử lý lệnh.
```

### 3.3 Dispatch lệnh — `jt-router`
```
1. Tin nhắn → tách prefix (mặc định "/") → tên lệnh.
2. Tra bảng alias (~20 alias: tt→tiktok, uid→id, lrc→lyric, tts→noi, gai→girl,
   nt→noitu, rs→restart, up→update, ...).
3. Kiểm tra role: 0 = mọi người, 1 = support/nhóm, 2 = admin bot.
   - Lệnh nhạy cảm: chặn ngoài nhóm admin đã đăng ký (require_admin_group_for_sensitive).
   - box_only: kiểm tra quyền trưởng/phó nhóm live qua API.
4. Cooldown riêng từng lệnh + chống spam chung 12 lệnh/10s/người.
5. Thứ tự xử lý: anti trước → game đang chơi → lệnh.
6. Chạy lệnh → trả lời: text / ảnh Canvas / file đính kèm (audioPath/imagePath/gifPath/...).
7. Lệnh không tồn tại → gợi ý lệnh gần giống. Đo latency từng bước của pipeline.
```

### 3.4 Pipeline anti — `jt-anti`
```
1. Mỗi nhóm có 1 map cờ anti (antilink, antiphoto, antivideo, antivoice, antistk,
   antigif, antifile, antilocation, antiqr, anticard, antiinvite, antijoin,
   antispam, antiword, antitaghide, antireaction, antiother, antidoodle,
   antistklag, antinude, antisex, antirecall...).
2. Lệnh toggle (vd /antilink on) chỉ ghi cờ on/off vào ThreadData (Supabase).
3. Khi có tin mới: đọc cờ của nhóm → kiểm tra loại tin vi phạm → xóa tin
   + cảnh cáo; đủ số lần → kick (antinude/antisex: qua AI kiểm duyệt ảnh trước).
4. antirecall: lấy tin gốc từ jt-cache rồi gửi lại nội dung đã thu hồi.
5. antispam/antijoin/antistklag: đếm tần suất theo user/thời gian, vượt ngưỡng thì chặn.
```

### 3.5 Game có state — `jt-games`
```
- Một phòng game = một state machine gắn với threadId (nhóm).
- caro: bàn 16x16, lượt X/O, đấu AI hoặc PvP, kiểm tra thắng 5 ô liên tiếp.
- noitu: nối từ theo lượt, kiểm tra từ hợp lệ + hết giờ lượt.
- sam/tlmn: chia bài 2–4 người, lượt đánh, báo Sâm, tính xu ảo.
- State lưu trong bộ nhớ + đồng bộ nhẹ vào store; hết giờ/không ai chơi → dọn phòng.
```

### 3.6 Lệnh thường — `jt-commands`
```
- Mỗi lệnh: parse args → gọi API (jt-zalo / jt-music / jt-media / jt-store)
  → format câu trả lời Y HỆT bản JS → gửi.
- Lệnh Canvas (menu/card/stats/jobs/welcome): lấy dữ liệu → jt-canvas vẽ
  theo đúng theme/layout cũ → gửi ảnh.
- Lệnh admin (restart/update/reloadconfig): restart = trả lời rồi exit(2);
  update = git pull rồi exit(2); reloadconfig = load lại config.yml thật.
```

## 4. Cấu trúc file/folder MỚI (đổi tên hoàn toàn)

Tên cũ là cấu trúc JS (core/, plugins/, utils/...) — bản Rust dùng lại hoàn toàn
theo miền. Bảng đối chiếu:

| Mới (Rust) | Cũ (JS) | Chứa gì |
|---|---|---|
| `Cargo.toml` (workspace) | `package.json` | Khai báo workspace + deps chung |
| `config.yml` (giữ nguyên) | `config.yml` | Config người dùng đã có |
| `apps/john-tran/src/main.rs` | `JohnTran.js` + `index.js` | Entry: login → listen → dispatch |
| `apps/john-tran/src/listen.rs` | `core/listen.js` (965 dòng) | Vòng listen, reconnect, watchdog, dedup, replay |
| `apps/john-tran/src/health.rs` | (mới, thay panel bridge) | Health server `/health`, `/qr`, `/` |
| `crates/jt-zalo/src/lib.rs` | `Zalo-Client` (thư viện ngoài) | Re-export client API |
| `crates/jt-zalo/src/login.rs` | `core/login.js` (404 dòng) | Login cookie/QR, lưu account+cookie |
| `crates/jt-zalo/src/client.rs` | `zalo-client` calls rải rác | send_message, get_user_info, add_user_to_group... |
| `crates/jt-config/src/lib.rs` | `config.yml` parse rải rác | Load config, đọc đủ field (kể cả privacy/services/music/canvas) |
| `crates/jt-router/src/lib.rs` | `core/handle/handleCommand.js` | Prefix, alias, role, cooldown, gợi ý lệnh |
| `crates/jt-router/src/gate.rs` | `evaluateCommandGateForUser` (N-API) | Duyệt role + quyền nhóm (viết lại bằng Rust) |
| `crates/jt-store/src/lib.rs` | `supabase/*` | Supabase PostgREST + mirror bộ nhớ |
| `crates/jt-store/src/cache.rs` | (mới) | LRU cache thật |
| `crates/jt-cache/src/lib.rs` | `rust/message-cache` + `utils/messageCache.js` | Cache 50k tin, stdin/stdout JSON |
| `crates/jt-anti/src/lib.rs` | `core/anti.js` (1639 dòng) + `plugins/commands/anti*.js` | Map cờ anti + pipeline kiểm tra |
| `crates/jt-games/src/lib.rs` | `plugins/commands/caro.js`, `noitu.js`, `sam.js`, `tlmn.js` | State machine 4 game |
| `crates/jt-music/src/lib.rs` | `core/music/*` | SoundCloud search/resolve/download, lyric, TTS |
| `crates/jt-media/src/lib.rs` | `plugins/commands/tiktok.js`, `getvd.js`, `getvoice.js`, `autodown.js`... | Tải media, tách audio |
| `crates/jt-canvas/src/lib.rs` | Canvas trong từng lệnh JS | Vẽ card: menu/card/stats/jobs/welcome |
| `crates/jt-canvas/src/theme.rs` | `theme/*` (Aurora) | Theme nền, màu, font — giữ nguyên mẫu vẽ |
| `crates/jt-commands/src/lib.rs` | `plugins/commands/` (64 file) | Registry 64 lệnh |
| `crates/jt-commands/src/admin.rs` | `admin.js`, `adduser.js`, `bot.js`, `cmd.js`, `events.js`, `restart.js`, `update.js`, `reloadconfig.js` | Nhóm quản trị |
| `crates/jt-commands/src/anti.rs` | `anti.js`, `anti*.js` (22 toggle) | Nhóm anti (toggle ghi cờ) |
| `crates/jt-commands/src/media.rs` | `getavt.js`, `getlink.js`, `getvd.js`, `getvoice.js`, `girl.js`, `hon.js`, `vdgirl.js`, `infofb.js`, `adc.js` | Nhóm media |
| `crates/jt-commands/src/music.rs` | `scl.js`, `lyric.js`, `noi.js` | Nhóm nhạc |
| `crates/jt-commands/src/fun.rs` | `caro.js`, `noitu.js`, `sam.js`, `tlmn.js` | Nhóm game (gọi jt-games) |
| `crates/jt-commands/src/system.rs` | `id.js`, `menu.js`, `stats.js`, `status.js`, `theme.js`, `topchat.js`, `jobs.js`, `card.js`, `welcome.js`, `autodown.js`, `autosend.js`, `autokick.js`, `delmsg.js`, `spam.js`, `spamsticker.js`, `stk.js` | Nhóm hệ thống |
| `panel/` (giữ, port sau) | `panel/` | Panel web + bridge |
| `docs/ARCHITECTURE.md` | (mới) | Bản sơ đồ này, đặt trong repo |

### Quy tắc đặt tên mới
- Crate: tiền tố `jt-` + tên miền ngắn gọn (`jt-zalo`, `jt-router`, `jt-anti`...).
- Binary: `apps/john-tran` — tên bot giữ nguyên `john-tran`.
- Module lệnh: gom theo nhóm chức năng, không phải 1 file/lệnh như JS.
- File: `snake_case.rs`; struct/fn: `PascalCase`/`snake_case` theo chuẩn Rust.
- Không còn thư mục `core/`, `plugins/`, `utils/` kiểu JS trong phần Rust.

## 6. Hiệu năng — phản hồi ngay lập tức, siêu nhanh, siêu mượt

Mục tiêu thiết kế, không phải cam kết số tuyệt đối (số đo thực tế báo cáo khi test):

- **Đường trả lời không chặn**: parse + dispatch + kiểm tra role chạy ngay khi tin
  đến. Mọi I/O chậm (API ngoài, tải media, vẽ Canvas, ghi Supabase) chạy
  async/task riêng, không giữ tin nhắn chờ.
- **Gọi in-process thay vì spawn process**: lệnh gọi thẳng thư viện Rust, không
  spawn binary mới cho mỗi lệnh như bản JS cũ (đây là nguồn chậm lớn nhất).
- **Tái sử dụng kết nối**: một WebSocket Zalo duy trì, HTTP client pool chung,
  không mở kết nối mới cho mỗi tin.
- **Cache**: menu text, avatar, kết quả SoundCloud (theo `cache_ttl`), theme —
  cache trong bộ nhớ, chỉ gọi lại khi hết hạn.
- **Ghi store bất đồng bộ**: ghi Supabase/topchat/panel chạy nền có retry, không
  nằm trên đường trả lời.
- **Đo latency từng bước** của pipeline (như bản JS đã làm). Mục tiêu nghiệm thu:
  TẤT CẢ lệnh phản hồi dưới 1 giây (bản JS hiện tại mất 1–10 phút). Lệnh nào phụ
  thuộc API ngoài chậm thì tối ưu bằng cache + gọi song song + trả lời ngay khi
  có kết quả tối thiểu; đo từng lệnh và báo cáo lệnh nào chưa đạt cùng lý do thật.
- **Nhanh hơn nhờ code, không nhờ cắt nội dung**: phản hồi giữ nguyên nội dung
  và format như JS.

## 5. Thứ tự làm

1. Dựng workspace mới theo mục 4, mang code Rust đã có (zalo-rs, router,
   music-cmd, storage, message-cache) vào đúng crate mới, đổi tên theo bảng.
2. Entry `apps/john-tran` chạy được: login → listen → router → 20 lệnh đã có.
3. Port tiếp 44 lệnh còn lại theo nhóm (admin → media → system → anti toggle →
   game → pipeline anti → autosend/topchat), giữ nguyên phản hồi.
4. Canvas: đối chiếu hình render với bản JS từng lệnh một trước khi chốt.
5. Verify: `cargo check --workspace` 0 lỗi, `cargo test` pass, chạy thử bot thật.
6. Commit thẳng main JOHNTRAN-JS theo từng bước, không tạo nhánh.
7. Chỉ xóa file JS cũ khi phần Rust thay thế nó đã verify chạy được.

## 6. Hiệu năng — phản hồi ngay lập tức (bổ sung 2026-11-25)

Bot Zalo có rất nhiều người dùng nên phải chịu tải song song; một lệnh
không được làm nghẽn cả hệ thống. Bản JS hiện tại phản hồi mất 1–10 phút
— đây là điểm user quan tâm nhất.

### 6.1 Tiêu chí nghiệm thu: mọi lệnh dưới 1 giây

- **Tất cả lệnh phải phản hồi dưới 1s, kể cả lệnh media/Canvas.**
  Đây là tiêu chí nghiệm thu, thay cho mọi mục tiêu cũ (~300ms text /
  ~2s media). Lệnh text mục tiêu ~300ms nằm trong ngân sách 1s đó.
- Đo latency từng lệnh khi nghiệm thu (đo từng bước pipeline như bản JS
  đã làm: parse → dispatch → role check → gọi API → format → gửi).
  Số đo thực tế sẽ đo ở phase verify, không bịa số.
- Lệnh nào phụ thuộc API ngoài quá chậm không thể dưới 1s thì phải đo và
  **báo cáo rõ lệnh đó + lý do thật + cách giảm (cache, ack sớm)** —
  không giấu, không bịa số.

### 6.2 Cách đạt được

- **Đường trả lời không chặn:** parse + dispatch + role check chạy ngay
  khi tin đến; mọi I/O chậm (gọi API ngoài, tải media, vẽ Canvas,
  ghi Supabase) chạy async/task riêng, không giữ tin nhắn chờ.
- **Xử lý song song:** các tin/lệnh khác nhau chạy song song trên tokio;
  các gọi API ngoài độc lập gọi song song thay vì nối tiếp; trả lời ngay
  khi có kết quả (ack sớm khi tác vụ nền còn chạy tiếp).
- **Ưu tiên gọi in-process thay vì spawn binary:** gọi thư viện Rust trực
  tiếp thay vì spawn binary/process mới cho mỗi lệnh như bản JS cũ —
  đó là nguồn chậm lớn nhất cần loại bỏ. Layout `jt-commands` (lệnh là
  module/hàm) chính là để phục vụ điều này; các `src/bin/*` giữ lại
  chỉ là tạm thời, phase sau chuyển dần sang in-process.
- **Tái sử dụng kết nối:** Zalo WS + HTTP client pool dùng chung, không
  mở kết nối mới mỗi lệnh.
- **Cache mạnh:** cache kết quả hay dùng (menu text, avatar, kết quả
  SoundCloud theo cache_ttl, theme); cache hit thì trả lời ngay không
  gọi API ngoài.
- **Ghi store bất đồng bộ có retry:** ghi Supabase không chặn đường trả
  lời; lỗi thì retry nền, không làm chậm tin nhắn.
- **Phản hồi giữ nguyên nội dung/format như JS** — nhanh hơn nhờ code,
  không phải nhờ cắt bớt nội dung.
