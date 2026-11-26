# Bot JOHNTRAN chạy như thế nào

> Tài liệu này nói về code Rust thật trong repo, không phải thiết kế trên giấy.
> Đọc trong 2 phút là hiểu. Muốn xem chi tiết kỹ thuật thì xuống mục
> "Tham khảo" ở cuối file.

## Xem luồng tin nhắn chạy

Mở file **`docs/flow.html`** bằng trình duyệt (bấm đúp là mở được,
không cần máy chủ). Sơ đồ có hiệu ứng: từng bước sáng lên theo lượt,
chấm sáng chạy dọc theo mũi tên, lặp lại liên tục.

Sơ đồ chữ (giống hệt trong file HTML):

```
Người dùng gửi tin trong nhóm Zalo
        ↓
Bot nhận tin (đường nối luôn mở tới Zalo)
        ↓
Router kiểm tra: đúng lệnh không? đủ quyền không? có spam không?
        ↓
Lệnh xử lý: tìm nhạc, chơi game, hoặc vẽ ảnh thẻ
        ↓
Bot gửi trả lời về đúng nhóm
        ↓
Người dùng nhận tin
```

## Bot chạy như thế nào

Bot chỉ là một chương trình chạy trên máy tính. Nó làm 4 việc, theo thứ tự:

1. **Đăng nhập Zalo.** Thử dùng cookie đã lưu trước. Không được thì
   hiện mã QR để quét bằng điện thoại.
2. **Nghe tin nhắn.** Bot giữ đường nối luôn mở tới Zalo, tin mới tới
   là bot biết ngay.
3. **Hiểu và chạy lệnh.** Tin nào bắt đầu bằng `/` là lệnh. Bot kiểm tra
   quyền rồi chạy.
4. **Gửi trả lời.** Kết quả gửi về đúng nhóm đã nhắn.

Nếu mất mạng, bot tự nối lại: chờ 5 giây, rồi 10, 20, 40, tối đa 60 giây.
Mất nối 3 lần liên tiếp, bot tự tắt để supervisor chạy lại nó.

## Lệnh ở đâu

Tất cả 64 lệnh nằm trong `crates/commands/`, chia theo nhóm việc:

| File | Lệnh trong đó |
|---|---|
| `admin.rs` | Lệnh quản trị: restart, adduser, bot, update, reloadconfig, cmd, events, admin |
| `syscmds.rs` | Lệnh hệ thống: id, menu, stats, topchat, jobs, card, welcome |
| `system.rs` | Lệnh status (bảng trạng thái bot) |
| `autocmds.rs` | Lệnh tự động: spam, spamsticker, stk, autodown, autosend |
| `eventcmds.rs` | Lệnh sự kiện: delmsg (xóa tin), autokick (tự đá) |
| `music.rs` | Nhạc: lyric (lời bài hát), noi (đọc giọng nói) |
| `themecmd.rs` | Lệnh theme (đổi ảnh nền) |
| `tiktok.rs` | Lệnh tiktok (tải video/nhạc) |
| `media.rs` | Lệnh media: getavt, getlink, getvd, getvoice, girl, hon, vdgirl, infofb, adc |
| `fun.rs` | Nối 4 game vào lệnh: caro, noitu, sam, tlmn |
| `metrics.rs` | Đếm số liệu: lệnh nào chạy nhiều, topchat nhóm nào nhắn nhiều |

Danh sách đủ 64 lệnh (tên, tên ngắn, quyền) nằm trong bảng
`COMMAND_REGISTRY` ở `crates/commands/src/admin.rs`.

Muốn biết một lệnh chạy trong code hay chạy bằng chương trình con riêng:
10 lệnh vẫn chạy bằng chương trình con riêng là `tiktok`, `infofb`,
`getavt`, `getvd`, `getvoice`, `vdgirl`, `girl`, `hon`, `adc`, `getlink`.
Còn lại chạy thẳng trong code.

## Thêm lệnh mới ra sao

1. Viết hàm lệnh mới trong file nhóm phù hợp ở `crates/commands/`.
2. Thêm 1 dòng vào bảng `COMMAND_REGISTRY` (`crates/commands/src/admin.rs`):
   tên lệnh, tên ngắn, quyền (0/1/2), nhóm, mô tả, cách dùng.
3. Nối lệnh vào router (`crates/router/src/lib.rs`) nếu lệnh cần đường
   chạy riêng (ví dụ lệnh game cần nhận cả tin nhắn thường, không chỉ lệnh).
4. Chạy `cargo check --workspace` rồi `cargo test --workspace` cho xanh.
5. Commit thẳng lên `main`.

## Từng phần làm gì

| Thư mục | Làm gì |
|---|---|
| `apps/john-tran/` | Chương trình chính: đọc cấu hình, đăng nhập, nghe tin nhắn. |
| `apps/john-tran-supervisor/` | Người trông bot: bot tắt thì chạy lại; `/update` thì lấy code mới rồi chạy lại. |
| `crates/zalo/` | Nói chuyện với Zalo: gửi tin, gửi ảnh, xóa tin, kick người. |
| `crates/router/` | Hiểu lệnh: tách tên lệnh, kiểm tra quyền, chống spam. |
| `crates/commands/` | 64 lệnh (xem bảng ở trên). |
| `crates/config/` | Đọc file `config.toml` và biến môi trường. |
| `crates/store/` | Lưu dữ liệu: file JSON trên máy, hoặc Supabase nếu có cấu hình. |
| `crates/cache/` | Nhớ tin nhắn vừa qua (để `/delmsg` và chống thu hồi tìm lại được). |
| `crates/music/` | Tìm và tải nhạc SoundCloud; lời bài hát. |
| `crates/media/` | Tải ảnh/video, ghép khung sticker, cache file media. |
| `crates/canvas/` | Vẽ ảnh: menu, thẻ hồ sơ, bảng trạng thái, bảng nhạc. |
| `crates/anti/` | 22 công tắc bảo vệ nhóm + kiểm tra tin nhắn vi phạm. |
| `crates/games/` | Luật chơi caro, nối từ, sâm lốc, tiến lên. |
| `crates/panel/` | Trang web quản lý bot: mở ở `/panel` (chung cổng với `/health`), có Tổng quan, Zalo Chat, Danh mục lệnh, Quản lý nhóm, Hồ sơ, Hệ thống. |

## Chống spam trong nhóm (Anti) hoạt động ra sao

Mỗi nhóm có 22 công tắc riêng (ví dụ `antilink`, `antispam`, `antirecall`).
Trong nhóm đã `/bot on`, quản trị nhóm gõ `/antilink on` để bật quan sát,
`/antilink off` để tắt. Sau khi bỏ tin trùng, bot kiểm tra các quy tắc cục bộ
trước khi xử lý lệnh. Khi khớp, bot chỉ ghi mã nhóm và tên quy tắc vào log.
Không gửi cảnh cáo, xóa tin, kick thành viên hoặc khôi phục tin đã thu hồi.

## Thẻ ảnh (Canvas) vẽ như thế nào

Thương hiệu cố định là **Aurora Cyber**, màu chính `#62dcff` (xanh cyan).
Lệnh `/theme` chỉ đổi **ảnh nền** (3 ảnh, gõ `1`, `2`, `3`, `random`,
`next` hoặc `reset`). Màu không đổi.

Menu mới là lưới 10 thẻ kính mờ trên nền ảnh: Info, Utility, Music, Game,
Tools, Anti, Group, Admin, Bot, Special — đủ 64 lệnh.

## Dữ liệu lưu ở đâu

- Mặc định: file JSON `data/store.json` trên máy chạy bot.
- Nếu có `SUPABASE_URL` + `SUPABASE_SERVICE_KEY`: bot lưu lên Supabase
  (5 bảng trong `supabase/schema.sql`). Xem `docs/SUPABASE_SETUP.md`.
- Lựa chọn ảnh nền: `theme/selection.json`.
- Tin nhắn vừa qua: worker `message-cache` giữ tối đa 50.000 tin.

## Lỗi thường gặp

| Hiện tượng | Nguyên nhân hay gặp | Cách xử lý |
|---|---|---|
| Bot không trả lời trong nhóm | Nhóm đang tắt bot | Quản trị gõ `/bot on` trong nhóm đó. |
| Quét QR rồi mà không vào | Cookie cũ hỏng | Xóa `account.json` + `cookie.json`, chạy lại để quét QR mới. |
| Lệnh báo "chưa có quyền" | Thiếu quyền 1 hoặc 2 | Thêm ID vào `support_bot` / `admin_bot` trong `config.toml`, rồi `/reloadconfig`. |
| `/scl` tìm không ra nhạc | Mạng hoặc host bị chặn | Kiểm tra `privacy.allowed_hosts` trong `config.toml` có `soundcloud.com` không. |
| Build lỗi `libwebp` trên Mac | Thiếu công cụ Xcode | Chạy `xcode-select --install`. |
| `/theme` báo không tải được ảnh | Mạng tới host ảnh lỗi | Kiểm tra mạng. Thiếu ảnh thì bot tự vẽ nền gradient thay thế. |

## Việc chưa xong

1. Nối cache tin nhắn. Anti đã thực thi thật (xóa tin, cảnh cáo, đủ 3 lần thì kick qua `Plan::enforce`, khi nhóm BẬT bot và bot có QTV trong nhóm — xem `docs/ANTI_MODERATION.md`); phần còn thiếu chỉ là cache tin nhắn.
2. Nối 10 lệnh còn chạy bằng chương trình con riêng sang chạy thẳng trong code.
3. Tick tự gửi `autosend` (60 giây một lần) chưa có.
4. Panel web bản Rust chưa làm (hiện chỉ có `docs/panel.html` tĩnh).
5. Game chưa có ví xu thật, chưa có hẹn giờ hết lượt, chưa có công tắc
   bật/tắt game theo nhóm.
6. QR đăng nhập thật chưa thử trên máy Mac của user với tài khoản Zalo thật.

---
---

## Tham khảo (chi tiết kỹ thuật — đọc khi cần)

### Cây thư mục sau dọn dẹp

```
JOHNTRAN-JS/
├── apps/
│   ├── john-tran/            # binary chính: main.rs, listen.rs, health.rs,
│   │   └── src/bin/bridge.rs #   update_report.rs; bridge HTTP nội bộ :4317
│   └── john-tran-supervisor/ # chạy bot làm tiến trình con (exit 2 → restart,
│                             #   exit 3 → git pull + build lại + restart)
├── crates/
│   ├── zalo/                 # wrapper Zalo (login cookie/QR, client API)
│   ├── config/               # load config.toml + env JT_<SECTION>__<KEY>
│   ├── router/               # lib.rs 3233 dòng: alias, role, cooldown, spam guard
│   ├── store/                # Store + ThreadData + Supabase PostgREST + JSON mirror
│   ├── cache/                # worker message-cache (stdin/stdout JSON) + client lib
│   ├── music/                # MusicEngine + SoundCloud search/resolve/download
│   ├── media/                # HttpClient, image_proc, ffmpeg engine, MediaCache, sticker_composite
│   ├── canvas/               # render.rs dispatch theo spec "type"; theme.rs (Aurora)
│   ├── commands/             # registry 64 lệnh + các nhóm lệnh (xem bảng ở trên)
│   ├── anti/                 # features/hub/toggle/handle/state/ai_check/qr_scan/url_scan
│   └── games/                # engine 4 game + lớp lệnh caro/noitu/sam/tlmn
├── assets/                   # spam/*.txt, autosend.json, girl.json, vdgirl.json,
│                             #   games/ghepchu-template.jpg (code đọc lúc chạy)
├── theme/                    # 3 ảnh nền + sources.json + README.md
├── data/                     # thư mục chạy (store.json, update-*.json); nội dung gitignore
├── docs/                     # ARCHITECTURE.md, flow.html + doc theo tính năng
├── supabase/schema.sql       # 5 bảng: bot_threads, bot_users, bot_metrics,
│                             #   bot_stats, bot_media_cache
├── config.toml               # cấu hình bot (xem README.md)
├── Cargo.toml                # workspace 13 thành viên, resolver 2
├── Cargo.lock                # pin zalo-rs d2ba2818 (DEVTRAN07/Zalo-rs)
└── Dockerfile                # build Docker đa tầng (rust:1-bookworm → debian slim)
```

### Luồng chi tiết (đọc cùng sơ đồ động `docs/flow.html`)

- **Login** (`crates/zalo/src/login.rs`): đọc `account.json` + `cookie.json`
  → login cookie; hỏng thì login QR tối đa 8 lần; QR base64 lưu `qr.png`
  và phục vụ ở `/qr` của health server. Health server chạy **trước** login
  trên `$PORT` (mặc định 8000): `/health`, `/qr`, `/`.
- **Listen** (`apps/john-tran/src/listen.rs`): nhận `ListenerEvent` qua
  WebSocket; chống trùng theo `cliMsgId` (giữ 1000 id gần nhất);
  watchdog 30 phút không có event thì cảnh báo; mất nối → chờ 5s → 60s;
  3 lần hỏng liên tiếp → thoát mã 2. Tin nhóm đã qua lọc được đếm cho
  `/topchat` (gom theo thread + ngày VN, flush 2,5 giây).
- **Dispatch** (`crates/router/src/lib.rs`): tách prefix (mặc định `/`) →
  `resolve_alias()` trước mọi kiểm tra → role 0/1/2 → cooldown từng lệnh →
  chống spam chung 12 lệnh/10 giây/người → chạy lệnh in-process hoặc spawn
  binary (timeout 30 giây). `restart` (exit 2) và `update` (exit 3) hẹn
  thoát sau 1,5 giây để tin nhắn kịp gửi đi.
- **Game qua tin thường:** `Router::handle_plain_message` + cổng
  `active_game_for_message` (thứ tự caro → noitu → sam → tlmn, 1 tin chỉ
  đi 1 game). `listen.rs:224` đã dùng đường này cho tin không có prefix.
- **Anti** (`crates/anti/`): 22 cờ trong `ThreadData` (`anti_link`,
  `anti_word`, `anti_undo`...; `antinude` + `antisex` chung cờ `anti_nude`).
  Pipeline kiểm tra (`handle.rs`, 3542 dòng) + `ai_check.rs` (OpenAI
  Moderations, timeout 8 giây, ngưỡng sexual mặc định 0,9) + `qr_scan.rs`
  (rqrr, timeout 5 giây, tối đa 5 MB) + `url_scan.rs` (POST scan-url;
  link `zalo.me/g` coi là không an toàn ngay) + `state.rs` (lưu bền
  `anti_state:<thread_id>`). Luồng nghe tin chỉ dùng bộ kiểm tra cục bộ,
  không gọi các dịch vụ quét hoặc lưu bộ đếm cảnh cáo.
- **Zalo wrapper** (`crates/zalo/src/client.rs`, 1984 dòng): `send_message`,
  `send_message_with_mentions`, `send_sticker`, `send_voice` +
  `upload_voice_url`, `delete_message`, `undo_message`,
  `remove_user_from_group`, `get_user_info`, `get_group_info`, `find_user`,
  `add_user_to_group`, `get_all_groups`, `send_card`, `send_video`,
  `send_link`, `add_reaction`, `upload_sticker_image`,
  `send_custom_sticker_url`, `fetch_zalo_media`, `scan_url`.
  Dựa trên `zalo-rs` v0.1.0 (pin `d2ba2818`, đã sửa lỗi gửi file/ảnh
  và đẩy lên `DEVTRAN07/Zalo-rs`).
- **Canvas** (`crates/canvas/src/render.rs`, 5797 dòng): dispatch theo
  `"type"` trong spec JSON: `menu`, `vip-card`, `card`, `profile_card`,
  `search_grid`, `now_playing`, `welcome`, `theme-settings`, `status`,
  `stats`, `jobs`, `events`, `admin`, `bot-groups`, `topchat`, `caro`,
  `sam`, `tlmn`, `noitu-guide`, `ghepchu`. `profile_card` khác `card`
  generic (thẻ Anti-Guard). `theme.rs` (1468 dòng): bảng `BACKGROUNDS`
  (3 ảnh kèm URL CDN), `read_theme_selection`, `load_theme_photo`.
- **Lệnh spawn binary còn lại** (10 lệnh, router `run_binary`, timeout 30 giây,
  parse JSON stdout): `tiktok`, `infofb`, `getavt`, `getvd`, `getvoice`,
  `vdgirl`, `girl`, `hon`, `adc`, `getlink`. Bản chạy thẳng trong code đã có
  cho 9/10 lệnh này trong `crates/commands/src/media.rs` (trừ `tiktok` cần
  thêm kiểu trả lời đa file vì JS gửi video + nhạc trong 1 tin).
- **Hiệu năng:** mục tiêu mọi lệnh trả lời dưới 1 giây. Đường trả lời
  không chặn; lệnh gọi thẳng trong code; một WebSocket Zalo duy nhất;
  HTTP client dùng chung; cache menu/avatar/SoundCloud/MediaCache
  (TTL 24 giờ, 500 MB); ghi store chạy nền có retry. `Metrics`
  (`record_command`...) đã có nhưng router chưa gọi nên `/stats` chưa có
  số liệu thật.

### Số liệu (đếm từ code thật, ngày 2026-11-25)

- **85 file Rust, 58.968 dòng** trong `apps/` + `crates/`.
- **481 hàm test** (`#[test]`). Lần chạy đầy đủ gần nhất (2026-11-25 ~16:39):
  pass toàn bộ, 0 lỗi.
- **64 lệnh** (bảng `COMMAND_REGISTRY`, có assert `len() == 64`).
  Menu hiển thị 10 nhóm, tổng 64 lệnh (Admin hiển thị 9; logic fallback
  đếm được 63 + lệnh `menu` không thuộc nhóm nào — giữ theo menu thật,
  xem `crates/router/src/lib.rs::menu_groups`).
- **13 thành viên workspace** (2 app + 11 crate).
- File dài chờ tách (chỉ tách sau khi xong việc khác, tránh đụng):
  `render.rs` 5797 dòng, `games/lib.rs` 4866, `admin.rs` 3034,
  router `lib.rs` 3233, `autocmds.rs` 2167, `syscmds.rs` 2112,
  `zalo/client.rs` 1984, `caro_cmd.rs` 1753, `commands/media.rs` 1573,
  `theme.rs` 1468.

### Lịch sử ngắn

- Bot gốc viết bằng Node.js (v4.0.0, 64 lệnh), repo `DEVTRAN07/JOHNTRAN-JS`.
- 2026-11-25: chuyển hoàn toàn sang Rust ngay trong repo này, không tạo
  bot/repo mới; giữ nguyên 64 lệnh, phản hồi và thẻ Canvas.
- 2026-11-25: xóa 745 file `.js` (chỉ giữ `docs/panel.js` cho trang panel
  tĩnh); dọn file chết + đổi tên crate bỏ tiền tố `jt-`; viết lại tài liệu.
- CI GitHub đang hỏng 1 bước (còn chạy `npm ci` + test `native/` +
  `rust/message-cache` đã xóa). Sửa tay trên web GitHub (app thiếu quyền
  workflows) hoặc cấp quyền workflows cho app.
