# Sơ đồ cấu trúc — Bot Zalo JOHNTRAN bản Rust thuần

> Tài liệu này mô tả src THẬT trong repo, không phải thiết kế trên giấy.
> Viết lại ngày 2026-11-25 sau đợt dọn code trùng (xóa 6 file binary chết).
> Mục tiêu không đổi: chuyển HOÀN TOÀN sang Rust, đủ 64 lệnh, **không đổi
> tên/bỏ/gộp lệnh nào**, card Canvas theo thiết kế mới, mọi phản hồi giữ
> nguyên nội dung/format như bản JS, chạy mượt.
> Repo đích: DEVTRAN07/JOHNTRAN-JS (làm tại chỗ, không tạo bot/repo mới).
> Commit WIP gần nhất lúc viết: `5bf7dbc` (main). File JS cũ vẫn còn trong
> repo — chỉ xóa khi phần Rust thay thế nó đã verify chạy được.

## 0. Trạng thái hiện tại (đọc trước khi tin bất cứ mục nào dưới đây)

- Workspace Cargo duy nhất, 12 thành viên (xem §4). Tổng ~32.000 dòng Rust.
- `cargo check -p jt-media` pass, `cargo check -p jt-music` pass (2026-11-25).
- `cargo check -p jt-commands` FAIL tại thời điểm viết: lỗi cú pháp trong
  khối test của `crates/jt-commands/src/lib.rs:771` (worker listen-pipeline
  đang sửa dở file đó, không phải lỗi của code lệnh).
- `cargo check --workspace` chưa xanh: `crates/jt-canvas/src/render.rs`
  đang được worker Canvas port lại theo thiết kế mới.
- Router vẫn spawn binary cho 13 lệnh (xem §5) — đây là phần trùng lặp
  user đã chỉ ra, đang được gỡ dần (xem §5.2).
- Chưa có: pipeline kiểm tra anti (chỉ có toggle ghi cờ), delmsg/autokick,
  supervisor cho `/update`, panel web bằng Rust (panel hiện tại là
  `docs/panel.html` + `docs/panel.js` chạy trong trình duyệt).

## 1. Nguyên tắc thiết kế

1. **Một workspace Cargo duy nhất**, chia crate theo miền (domain), không chia theo file JS cũ.
2. **Lệnh là hàm Rust gọi in-process**: mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`
   trong `jt-commands` (quy ước trong `crates/jt-commands/src/lib.rs`).
   `CmdCtx` mang thread_id, is_group, uid_from, args, config, thread_store,
   `bot: Option<&ZaloBot>`, started_at — và mới thêm `mentions`, `quoted`
   (media tin được reply), `quoted_uid` do worker listen-pipeline bổ sung.
3. **Hành vi giữ nguyên 100%**: cùng prefix `/`, cùng alias (`tt`, `uid`, `lrc`,
   `tts`, `gai`, `nt`, `rs`, `up`...), cùng role 0/1/2, cùng câu trả lời.
4. **Canvas là hợp đồng hình ảnh**: menu/card/stats/jobs/welcome render theo
   thiết kế mới (xem §7), không phải bản cũ.
5. **Không có `unwrap()` trên đường nóng**: lỗi I/O, API, parse đều trả
   `Result` và log, bot không chết vì một tin nhắn lỗi.
6. **Async toàn bộ** (tokio): listen, gửi tin, gọi API, ghi store đều không chặn nhau.

## 2. Sơ đồ luồng tổng thể (đúng src hiện tại)

```
                         ┌─────────────────────┐
                         │   Zalo (WS + API)   │
                         └────────┬────────────┘
                                  │ ListenerEvent
                         ┌────────▼────────────┐
                         │  apps/john-tran     │
                         │  main.rs + listen   │
                         │  - dedup cliMsgId   │
                         │  - watchdog 30 phút │
                         │  - reconnect 5s→60s │
                         │  - old_messages:    │
                         │    chỉ log, chưa    │
                         │    thực thi lại     │
                         └────────┬────────────┘
                                  │ Message đã lọc
                         ┌────────▼────────────┐
                         │  jt-router          │
                         │  prefix → alias →   │
                         │  role 0/1/2 →       │
                         │  cooldown → spam    │
                         │  guard 12 lệnh/10s  │
                         └────────┬────────────┘
                                  │
              ┌───────────────────┼───────────────────┐
              ▼                   ▼                   ▼
   ┌──────────────────┐ ┌──────────────────┐ ┌──────────────────┐
   │ jt-commands      │ │ jt-canvas        │ │ jt-music /       │
   │ hàm lệnh gọi     │ │ render_png(spec) │ │ jt-media (lib)   │
   │ in-process       │ │ menu/status/     │ │ scl/lyric/noi +  │
   │ (xem §5.1)       │ │ welcome/theme... │ │ tải media        │
   └────────┬─────────┘ └────────┬─────────┘ └────────┬─────────┘
            │                    │                    │
            │   ┌────────────────┴────────────────────┘
            │   │ 13 lệnh CÒN spawn binary (xem §5.2):
            │   │ tiktok, infofb, getavt, getvd, getvoice,
            │   │ vdgirl, girl, hon, autosend, autodown,
            │   │ adc, getlink, card — router chạy binary
            │   │ rồi parse JSON stdout (timeout 30s).
            ▼
   ┌────────────────────────────────────────┐
   │ jt-zalo send_message / upload          │
   │ (qua ZaloBot đã login)                 │
   └────────────────────────────────────────┘

   Chưa nối dây vào listen (phase sau — ghi rõ trong
   apps/john-tran/src/listen.rs):
   - jt-cache (ghi tin cho delmsg/antirecall)
   - topchat (đếm tin theo user/ngày)
   - panel record (schedulePanelIncomingRecord)
   - kiểm tra nhóm đã /bot on (cờ bot_enabled đã có
     trong ThreadData, chưa kiểm tra ở listen)

   Dịch vụ nền:
   - jt-store: Supabase PostgREST (bot_threads/bot_users/
     bot_metrics/bot_stats) + mirror JSON local
   - bridge (apps/john-tran/src/bin/bridge.rs): HTTP nội bộ
     :4317, /render → canvas-render, /image → image-proc,
     /media → media (spawn 3 binary jt-canvas/jt-media)
```

## 3. Thuật toán chính (đúng logic JS, viết lại bằng Rust)

### 3.1 Login — `crates/jt-zalo/src/login.rs` + `client.rs`
```
1. Đọc account.json + cookie.json (nếu có) → login bằng cookie.
2. Cookie fail → login QR, tối đa 8 lần, backoff giữa các lần.
   QR base64 → lưu qr.png + phục vụ qua /qr của health server.
3. Login thành công → lưu lại account.json + cookie.json.
4. main.rs: health server chạy TRƯỚC khi login; sau login gắn ZaloBot
   vào router (set_bot); spawn bridge nếu có binary bridge.
```

### 3.2 Listen — `apps/john-tran/src/listen.rs`
```
1. Mở WebSocket listen, nhận ListenerEvent.
2. Dedup theo cliMsgId (giữ tối đa 1000 id gần nhất).
3. old_messages: chỉ log, KHÔNG thực thi lại lệnh cũ.
4. Watchdog 30 PHÚT không có event thì cảnh báo (nhóm im lặng là
   bình thường; bản sơ đồ cũ ghi 30s là SAI — giữ 30 phút như JS).
5. Mất kết nối → reconnect 5s → 60s (CHƯA có jitter 15% như JS).
   3 lần fail liên tiếp → thoát mã 2 (để Render restart).
6. Mọi tin đến: router xử lý lệnh → gửi lại qua jt-zalo.
```

### 3.3 Dispatch lệnh — `crates/jt-router/src/lib.rs` (1 file, 1539 dòng)
```
1. Tin nhắn → tách prefix (mặc định "/") → tên lệnh.
2. resolve_alias() ngay sau khi tách lệnh, TRƯỚC mọi kiểm tra
   (disabled/admin/spam): tt→tiktok, uid→id, lrc/loibaihat→lyric,
   tts/doc→noi, gai→girl, kiss/hôn→hon, nt→noitu, rs→restart,
   up/capnhat→update, gl/link→getlink, avt/avatar→getavt,
   vd/getvideo→getvd, gvo/voice→getvoice, fb/fbinfo→infofb,
   sp/chui/tag→spam, sst/sticker→spamsticker, sk/event→events,
   wel→welcome, topmsg→topchat, menutheme/doimau/wallpaper→theme,
   thongke/metrics→stats, getcode/upcode→adc, autodl→autodown,
   kick/tucam→autokick, cardinfo/userinfo/info→card,
   queue/jobstatus→jobs, reset/reboot→reloadconfig,
   saml/samloc→sam, tienlen/tienlenmiennam→tlmn, vdgai→vdgirl,
   tinhtrang/system→status, command→cmd, utility→public,
   group→manager, bot→mybot, special→hidden (slug menu).
3. Kiểm tra role 0/1/2 + cooldown riêng từng lệnh + chống spam
   chung 12 lệnh/10s/người.
4. Chạy lệnh: in-process (§5.1) hoặc spawn binary (§5.2) →
   trả Reply::Text / Attachment { text, file } / None.
5. Thoát process (restart exit 2, update exit 3): router KHÔNG exit
   ngay — hẹn thoát sau 1.5s để tin nhắn kịp gửi đi như JS.
```

### 3.4 Anti — `crates/jt-anti` + router (CHỈ toggle, CHƯA có pipeline kiểm tra)
```
1. FEATURES: 22 toggle, mỗi toggle 1 cờ trong ThreadData
   (anti_card, anti_doodle, anti_file, anti_gif, anti_danger_link,
   anti_join, anti_link, anti_location, anti_nude, anti_other,
   anti_photo, anti_qr, anti_reaction, anti_undo, anti_sticker,
   anti_sticker_spam, anti_taghide, anti_video, anti_voice, anti_word).
   antinude + antisex CHUNG cờ anti_nude.
2. Lệnh toggle chỉ: nhóm-only → QTV-only → hiện trạng / bật-tắt →
   chặn bật khi bot không đủ quyền → chặn antinude/antisex khi thiếu
   OPENAI_API_KEY → ghi cờ → gửi thẻ notice (chip "ANTI / ENABLED|DISABLED").
3. Pipeline kiểm tra tin vi phạm (xóa/kick/cảnh cáo, antirecall khôi phục
   từ jt-cache, đếm join/reaction, kiểm duyệt ảnh nude bằng AI):
   CHƯA LÀM — phase sau, cần event message/undo/reaction/group_event.
```

### 3.5 Game có state — `crates/jt-games`
```
- Một phòng game = một state machine gắn với threadId (nhóm).
- caro: bàn 16x16, thắng 5 liên tiếp, AI, solo/PvP, lượt 60s,
  lobby 5 phút, điểm sao, BXH (crates/jt-games/src/caro_cmd.rs).
- noitu: classic + solo + quick + room, chuẩn hóa bỏ dấu.
- sam: chia 10 lá, báo Sâm, tới trắng 5 loại.
- tlmn: chia 13 lá, chặt đôi thông/tứ quý, tới trắng 8 loại.
- State chỉ trong bộ nhớ (restart mất ván); chưa trừ/cộng ví xu thật
  (settlement chỉ tính sổ); chưa render Canvas (gửi text).
- ĐANG DỞ: 2 lớp lệnh /caro trùng nhau (fun.rs::caro mỏng của worker
  game W7 vs caro_cmd.rs đầy đủ) — worker Caro đang gộp thành 1.
```

### 3.6 Lệnh thường — `crates/jt-commands`
```
- Mỗi lệnh: parse args → gọi API (jt-zalo / jt-music / jt-media / jt-store)
  → format câu trả lời Y HỆT bản JS → gửi.
- Lệnh Canvas (menu/card/stats/jobs/welcome): lấy dữ liệu → jt-canvas
  vẽ theo thiết kế mới (§7) → gửi ảnh; lỗi vẽ → trả text dự phòng
  đúng nhánh catch của JS.
- restart (alias rs, role 2): trả lời "Tiến hành khởi động lại bot"
  rồi exit(2).
- update (alias up/capnhat, role 2): KHÔNG git pull trong bot — ghi
  data/update-request.json {id, botName, threadId, threadType, createdAt}
  rồi exit(3) để supervisor git pull + restart. Supervisor Rust CHƯA CÓ;
  chạy trực tiếp không có supervisor thì trả đúng lỗi "no supervisor" như JS.
- reloadconfig (alias reset/reboot, role 2): load lại config.yml thật.
```

## 4. Cấu trúc file/folder THẬT (sau đợt dọn 2026-11-25)

Workspace root `Cargo.toml`: 12 thành viên, resolver 2, release
opt-level 2, lto thin, codegen-units 1, strip. Không còn thư mục
`core/`, `plugins/`, `utils/` kiểu JS trong phần Rust — nhưng file JS
cũ vẫn còn nguyên trong repo (chưa xóa, xem §0).

| File Rust thật | JS cũ tương ứng | Chứa gì |
|---|---|---|
| `apps/john-tran/src/main.rs` | `JohnTran.js` + `index.js` | Entry: config → health trước login → cookie login / QR tối đa 8 lần → Supabase sync → `listen::serve`; spawn `bridge` nếu có |
| `apps/john-tran/src/listen.rs` | `core/listen.js` (965 dòng) | Vòng listen (§3.2). Chưa có hook jt-cache/topchat/panel/bot-on |
| `apps/john-tran/src/health.rs` | (mới) | Health server `$PORT` mặc định 8000: `/health`, `/qr`, `/` |
| `apps/john-tran/src/bin/bridge.rs` | (mới) | HTTP nội bộ :4317: `/render` → canvas-render, `/image` → image-proc, `/media` → media |
| `crates/jt-zalo/src/lib.rs` | `Zalo-Client` (thư viện ngoài) | Re-export client API |
| `crates/jt-zalo/src/login.rs` | `core/login.js` | Login cookie/QR, lưu account+cookie |
| `crates/jt-zalo/src/client.rs` | zalo-client calls rải rác | send_message, get_user_info, get_group_info, find_user, add_user_to_group, get_all_groups |
| `crates/jt-config/src/lib.rs` (953 dòng) | `config.yml` parse rải rác | Load config đủ field: privacy.allowed_hosts, music.*, services.*, panel.*, admin.users, check_update, logging_level; env override `JT_<SECTION>__<KEY>` thắng file; đọc `.env` cạnh config.yml |
| `crates/jt-router/src/lib.rs` (1539 dòng) | `core/handle/handleCommand.js` | Toàn bộ router: alias, role, cooldown, spam guard, in-process arms + spawn binary (§5) |
| `crates/jt-store/src/lib.rs` | `supabase/*` | Store + ThreadData (20 cờ anti + bot_enabled + event_welcome...) |
| `crates/jt-store/src/cache.rs` | (mới) | LRU cache thật (get/put/evict) |
| `crates/jt-store/src/json.rs` | (mới) | Mirror JSON local |
| `crates/jt-store/src/metrics.rs` | (mới) | Đếm metric |
| `crates/jt-store/src/supabase.rs` | `core/storage/supabase.js` | PostgREST thật: sync 4 bảng, set/delete chỉ Ok khi remote nhận |
| `crates/jt-store/src/threads.rs` | (mới) | get_data ThreadData |
| `crates/jt-store/src/users.rs` | (mới) | is_admin qua key `admin:<uid>` |
| `crates/jt-cache/src/main.rs` (412 dòng) | `rust/message-cache` + `utils/messageCache.js` | **Binary worker** stdin/stdout JSON, cache 50k tin, flush file. KHÔNG phải lib — chưa nối dây vào listen (phase sau, cho delmsg/antirecall) |
| `crates/jt-music/src/lib.rs` | `core/music/*` | MusicEngine + Pending |
| `crates/jt-music/src/command.rs` | `core/music/*` | parse_args, MusicAction |
| `crates/jt-music/src/models.rs` | `core/music/*` | pick_prompt, track_card, track_header |
| `crates/jt-music/src/soundcloud.rs` (754 dòng) | `core/music/soundcloud.js` | SoundCloud search/resolve/download |
| `crates/jt-media/src/lib.rs` | — | Khai báo module lib: http_client, image_proc, media |
| `crates/jt-media/src/http_client.rs` | http-client cũ | HttpClient allowlist host + DoH (lib; binary đã xóa vì không còn ai gọi) |
| `crates/jt-media/src/image_proc.rs` | image-proc cũ | resize/round/crop/thumbnail (lib; binary giữ vì bridge /image còn gọi) |
| `crates/jt-media/src/media.rs` (89 dòng) | media cũ | **Engine ffmpeg**: Spec + run (convert_framed, convert_static, probe, thumbnail). KHÁC với jt-commands/src/media.rs (xem §6.2) |
| `crates/jt-canvas/src/lib.rs` | — | Re-export render |
| `crates/jt-canvas/src/render.rs` (2420 dòng) | `core/canvas/*.js` | dispatch theo spec `"type"` (xem §7). Đang port lại thiết kế mới |
| `crates/jt-canvas/src/theme.rs` (1350 dòng) | `core/canvas/brandTheme.js` | aurora_palette (accent `#62dcff`) + default_palette cũ |
| `crates/jt-canvas/src/menu_icons.rs` | `core/canvas/menuIcons.js` | Icon danh mục menu |
| `crates/jt-canvas/src/ui_core.rs` + `ui_core/{styled,music_ui,reply}.rs` | (cũ) | StyledText, search_list, now_playing (thiết kế CŨ — xem §7) |
| `crates/jt-canvas/src/bin/canvas-render.rs` | (mới) | Công cụ dev: đọc spec JSON stdin → PNG stdout; bridge /render cũng gọi nó |
| `crates/jt-commands/src/lib.rs` (961 dòng) | `plugins/commands/` | Registry + quy ước CmdCtx/CmdReply; đang được worker listen-pipeline thêm mentions/quoted (dở dang, lỗi cú pháp ở khối test) |
| `crates/jt-commands/src/admin.rs` (3034 dòng) | admin/adduser/bot/restart/update/reloadconfig | Nhóm quản trị (trả AdminStep để router diễn giải). cmd/events/admin đang được worker khác nối thêm |
| `crates/jt-commands/src/anti.rs` (2 dòng) | — | **Stub rỗng** (chỉ comment). Logic anti thật ở crate jt-anti (§6.1) |
| `crates/jt-commands/src/autocmds.rs` (2168 dòng) | spam/spamsticker/stk/autodown/autosend | Nhóm tự động/spam (in-process; router chưa nối dây — vẫn spawn bin) |
| `crates/jt-commands/src/fun.rs` (1517 dòng) | caro/noitu/sam/tlmn | Hàm lệnh game mỏng gọi jt-games. Hàm caro trùng với caro_cmd.rs — đang gộp |
| `crates/jt-commands/src/media.rs` (1578 dòng) | getavt/getlink/getvd/getvoice/girl/hon/vdgirl/infofb/adc | Nhóm media in-process (9 lệnh). Router chưa nối dây — vẫn spawn bin (§5.2) |
| `crates/jt-commands/src/music.rs` (448 dòng) | lyric/noi (+ scl qua jt-music) | lyric (LRCLIB) + noi (Google TTS). Router ĐÃ nối in-process |
| `crates/jt-commands/src/syscmds.rs` (2113 dòng) | id/menu/stats/topchat/jobs/card/welcome | Nhóm hệ thống (menu_spec đúng thiết kế mới; stats/jobs/topchat cần snapshot từ router) |
| `crates/jt-commands/src/system.rs` | status | Lệnh status (main chat giữ): metrics /proc, spec status, render Aurora 1280×896 |
| `crates/jt-anti/src/lib.rs` | `core/anti.js` + `plugins/commands/anti*.js` | Re-export features/hub/toggle |
| `crates/jt-anti/src/features.rs` | antiToggle.js | Bảng 22 toggle (name/key/label/detail/usage) |
| `crates/jt-anti/src/hub.rs` | anti.js (hub) | plan_hub, MENU_ITEMS, build_menu_text |
| `crates/jt-anti/src/toggle.rs` | antiToggle.js | plan_toggle (đúng luồng JS: nhóm-only → QTV → trạng thái → chặn quyền bot → chặn AI key → lưu cờ → notice) |
| `crates/jt-games/src/lib.rs` (4844 dòng) | caro/noitu/sam/tlmn | Engine 4 game (state machine) |
| `crates/jt-games/src/caro_cmd.rs` (1753 dòng) | `plugins/commands/caro.js` | Lớp lệnh /caro đầy đủ (solo/pvp/join/bxh/reset/on/off, sao, timeout) |

### Quy tắc đặt tên
- Crate: tiền tố `jt-` + tên miền (`jt-zalo`, `jt-router`, `jt-anti`...).
- Binary: `apps/john-tran` — tên bot giữ nguyên `john-tran`.
- Module lệnh: gom theo nhóm chức năng, không phải 1 file/lệnh như JS.
- File: `snake_case.rs`; struct/fn: `PascalCase`/`snake_case` theo chuẩn Rust.

## 5. Lệnh nào in-process, lệnh nào còn spawn binary (phần user phàn nàn "src trùng")

### 5.1 Đã in-process (router gọi hàm Rust trực tiếp, không spawn)

| Lệnh | Ở đâu | Ghi chú |
|---|---|---|
| scl / music / nhac | jt-music (MusicEngine) | search/resolve/download SoundCloud |
| lyric (+ loibaihat/lrc) | jt-commands/src/music.rs `run_lyric` | LRCLIB, timeout 15s, 2 lần thử |
| noi (+ tts/doc) | jt-commands/src/music.rs `run_noi` | Google TTS, chunk ≤180 ký tự, tối đa 900 |
| status (+ tinhtrang/system) | jt-commands/src/system.rs + jt-canvas | spec status → render_png Aurora |
| menu / help | router `menu_text` (text) + syscmds `menu_spec` (Canvas) | menu_spec đúng thiết kế mới; render menu_grid cũ đang port lại |
| id, upt, stats (text) | router trực tiếp / syscmds | upt tính từ started_at; stats text |
| restart, adduser, bot, update, reloadconfig | jt-commands/src/admin.rs (AdminStep) | role 2; restart exit 2, update exit 3 (§3.6) |
| anti (hub) + 22 toggle | jt-anti (plan_hub/plan_toggle) | chỉ ghi cờ ThreadData, chưa có pipeline kiểm tra |
| id, stats, topchat, jobs, card, welcome | jt-commands/src/syscmds.rs | cần router truyền snapshot/mentions/quoted (đang nối dây) |

### 5.2 Còn spawn binary (router `run_binary`, timeout 30s, parse JSON stdout)

Đây là lý do src trông trùng: 9 lệnh media + card + autosend + autodown
đã có bản hàm in-process trong jt-commands (media.rs / syscmds.rs /
autocmds.rs) nhưng router VẪN gọi binary cũ. Xóa binary ngay lúc này sẽ
làm các lệnh đó chết — phải nối dây router sang hàm in-process TRƯỚC,
rồi mới xóa binary. Thứ tự đó là việc của worker router (đang làm).

| Binary (src/bin) | Router gọi | Bản in-process đã có (chưa nối dây) |
|---|---|---|
| jt-media: tiktok | `run_binary("tiktok")` | CHƯA CÓ — tiktok chỉ có bản binary |
| jt-media: infofb | `run_binary("infofb")` | jt-commands/src/media.rs `run_infofb` |
| jt-media: getavt | `run_binary("getavt")` | jt-commands/src/media.rs `run_getavt` |
| jt-media: getvd / getvoice / vdgirl | `run_binary(&cmd)` | jt-commands/src/media.rs (3 hàm) |
| jt-media: girl / hon | `run_binary(&cmd)` | jt-commands/src/media.rs (2 hàm) |
| jt-media: autodown | `run_binary("autodown")` | jt-commands/src/autocmds.rs |
| jt-media: adc | `run_binary("adc")` | jt-commands/src/media.rs `run_adc` |
| jt-media: getlink | `run_binary("getlink")` | jt-commands/src/media.rs `run_getlink` |
| jt-commands: autosend | `run_binary(&cmd)` | jt-commands/src/autocmds.rs |
| jt-commands: card | `run_binary("card")` | jt-commands/src/syscmds.rs `run_card` |

Binary bridge còn dùng (KHÔNG phải lệnh, không xóa):
`canvas-render` (bridge /render + dev), `image-proc` (bridge /image),
`media` (bridge /media → jt-media::media::run).

### 5.3 Đã xóa đợt dọn 2026-11-25 (6 file, đã kiểm tra không còn ai spawn)

- `crates/jt-music/src/bin/lyric.rs`, `noi.rs` — router đã in-process (§5.1).
- `crates/jt-commands/src/bin/menu.rs`, `upt.rs` — router đã in-process (§5.1).
- `crates/jt-media/src/bin/http-client.rs` — không còn ai gọi (bridge chỉ
  gọi canvas-render/image-proc/media; panel gọi HTTP bridge, không gọi binary).
  Module lib `jt_media::http_client` vẫn giữ cho phase sau gọi in-process.
- `crates/jt-canvas/src/bin/demo.rs` — demo in JSON của ui_core thiết kế cũ,
  không ai gọi. (canvas-render.rs giữ lại — công cụ dev + bridge dùng.)

## 6. Hai chỗ tưởng trùng tên (đã kiểm tra, KHÔNG gộp)

### 6.1 `crates/jt-commands/src/anti.rs` vs crate `jt-anti`
- `anti.rs` chỉ có 2 dòng comment, không có code nào — là stub giữ chỗ từ
  lúc dựng khung. Mọi logic anti thật nằm ở crate `jt-anti`
  (features/hub/toggle) và router gọi thẳng `jt_anti::*`.
- Không xóa được đợt này vì `crates/jt-commands/src/lib.rs:10` còn khai
  `pub mod anti;` (xóa file mà không sửa dòng đó thì crate không biên dịch).
  Việc còn lại: 1 dòng — xóa file + xóa khai báo mod, làm sau khi các
  worker xong (tránh đụng file lib.rs đang có người sửa).

### 6.2 `crates/jt-media/src/media.rs` vs `crates/jt-commands/src/media.rs`
- Hai tầng khác nhau thật, giữ cả hai:
  - `jt-media/src/media.rs` (89 dòng) = **engine ffmpeg**: `Spec` + `run()`
    (convert_framed, convert_static, probe, thumbnail). Dùng bởi binary
    `media` mà bridge /media spawn.
  - `jt-commands/src/media.rs` (1578 dòng) = **lớp lệnh**: 9 hàm lệnh
    (getavt, getlink, getvd, getvoice, girl, hon, vdgirl, infofb, adc).
    Nó chỉ dùng jt-media ở mức tài sản (`include_str!` hon.json), còn
    HTTP/ffmpeg thì tự làm (getvoice tự gọi ffprobe/ffmpeg trong
    `spawn_blocking`).
- Nợ nhỏ ghi nhận: getvoice tự gọi ffmpeg thay vì dùng lại
  `jt-media::media::run` (op khác nhau: transcode audio vs convert
  ảnh) — gộp sau nếu cần, không phải trùng logic y hệt.

## 7. Canvas + theme (thiết kế mới, user đã chốt)

- Thương hiệu cố định **Aurora Cyber** (`core/canvas/brandTheme.js`,
  accent `#62dcff`): màu thương hiệu không đổi.
- **`/theme` chỉ chọn ẢNH NỀN, không chọn màu**: 3 ảnh Aurora Muse
  01/02/03 (`core/canvas/themeBackgrounds.js`, tải khi cần, thiếu ảnh
  thì fallback gradient Aurora), cú pháp `theme [1|2|3|random|next|reset]`,
  lưu `theme/selection.json`, mặc định random.
  `core/canvas/menuPalette.js` (preset màu blue-neon/gold/ocean...) là
  CODE JS CŨ CHẾT — không file JS nào dùng — KHÔNG port thành bộ chọn màu.
- Menu mới: **lưới 10 thẻ danh mục kính mờ trên nền ảnh photo**, không phải
  lưới lệnh cũ: INFO 2, UTILITY 6, MUSIC 2, GAME 4, TOOLS 4, ANTI 24,
  GROUP 3, ADMIN 9, BOT 6, SPECIAL 4 (tổng 64 lệnh); header JOHNTRAN-JS +
  "DANH SÁCH TÍNH NĂNG" + đồng hồ; footer avatar người gọi +
  "10 DANH MỤC · 64 LỆNH" + PREFIX / + v4.0.0. Dữ liệu từ
  `collectMenuGroups`, thứ tự ưu tiên
  ["info","public","music","game","tools","test","anti","manager","admin","bot","hidden"].
- Dispatch hiện tại trong `jt-canvas/src/render.rs` (đang port lại):
  `menu/menu_grid` (layout CŨ — đang thay), `menu-folder`, `vip/vip-card`,
  `card`, `music-grid/search_grid`, `music-nowplaying/now_playing`,
  `welcome/goodbye`, `theme/theme-settings`, `status` (thiết kế mới xong:
  Aurora, 1280×896). `ui_core/*` + `menu_icons.rs` còn mang thiết kế cũ.
- User dặn 2026-11-25: dừng bàn/chỉnh thiết kế card, tập trung cho bot
  chạy được trước; khi bot chạy được user sẽ báo chỉnh sửa card sau.

## 8. Hiệu năng — phản hồi ngay lập tức, siêu nhanh, siêu mượt

Mục tiêu nghiệm thu: **TẤT CẢ lệnh phản hồi dưới 1 giây** (bản JS hiện mất
1–10 phút). Bot Zalo có rất nhiều người dùng nên phải chịu tải song song,
không để một lệnh làm nghẽn cả hệ thống. Số đo thực tế báo cáo khi test,
không bịa số; lệnh nào phụ thuộc API ngoài chậm thì đo và báo rõ lý do thật.

- **Đường trả lời không chặn**: parse + dispatch + kiểm tra role chạy ngay
  khi tin đến. I/O chậm (API ngoài, tải media, vẽ Canvas, ghi Supabase)
  chạy async/task riêng.
- **Gọi in-process thay vì spawn binary**: lệnh gọi thẳng thư viện Rust.
  Đây là nguồn chậm lớn nhất — nhưng §5.2 cho thấy 13 lệnh VẪN spawn
  binary (mỗi lần gọi là 1 process + timeout 30s). Xóa spawn là việc
  còn lại quan trọng nhất của router.
- **Tái sử dụng kết nối**: một WebSocket Zalo duy trì, HTTP client pool
  chung (`reqwest::Client` trong Router), không mở kết nối mới mỗi lệnh.
- **Cache**: menu text, avatar, kết quả SoundCloud (theo `cache_ttl`),
  theme — cache trong bộ nhớ, chỉ gọi lại khi hết hạn.
- **Ghi store bất đồng bộ**: ghi Supabase/topchat chạy nền có retry,
  không nằm trên đường trả lời.
- **Đo latency từng bước** của pipeline (như bản JS đã làm).
- **Nhanh hơn nhờ code, không nhờ cắt nội dung**: phản hồi giữ nguyên
  nội dung và format như JS.

## 9. Việc còn lệch so với sơ đồ này (todo, không giấu)

1. **Router chưa nối dây xong**: 13 lệnh còn spawn binary (§5.2); game
   (fun.rs/caro_cmd.rs) chưa nối dây vào router; syscmds cần snapshot/
   mentions/quoted từ router; listen-pipeline (mentions/quoted/voice)
   đang làm dở, làm hỏng biên dịch jt-commands tạm thời (§0).
2. **File dài chờ tách** (chỉ tách sau khi các worker xong, tránh đụng):
   jt-games lib.rs 4844 dòng, admin.rs 3034, render.rs 2420,
   autocmds.rs 2168, syscmds.rs 2113, caro_cmd.rs 1753,
   jt-commands media.rs 1578, router lib.rs 1539, fun.rs 1517,
   theme.rs 1350, jt-commands lib.rs 961.
3. **Trùng Caro đang gỡ**: fun.rs::caro vs caro_cmd.rs (§3.5).
4. **Stub anti.rs rỗng** (§6.1): xóa file + 1 dòng khai báo mod sau.
5. **Canvas đang port lại** (§7): render.rs chưa xanh; menu/vip/music/
   welcome còn layout cũ; chỉ status xong thiết kế mới.
6. **Chưa làm**: pipeline kiểm tra anti, delmsg/autokick (cần event
   pipeline), supervisor `/update`, panel Rust, topchat đếm realtime,
   jt-cache nối dây vào listen, nhóm mặc định tắt (/bot on) chưa kiểm
   tra ở listen, reconnect chưa có jitter 15%, old_messages chưa lọc
   theo timestamp.
7. **Chưa verify**: QR login thật chỉ test được trên Render với tài khoản
   Zalo thật (sandbox reqwest tới id.zalo.me lỗi, curl thì được qua proxy).

## 10. Thứ tự làm tiếp

1. Worker router nối dây: media/card/autosend/autodown sang hàm
   in-process (§5.2) → xóa 11 binary lệnh + 2 binary jt-commands đó.
2. Worker Caro gộp xong trùng → worker listen-pipeline sửa xong lỗi
   cú pháp lib.rs → `cargo check --workspace` xanh.
3. Worker Canvas port xong render thiết kế mới (menu/vip/music/welcome/theme).
4. Verify: `cargo check --workspace` 0 lỗi, `cargo test` pass, đo latency
   từng lệnh với tiêu chí <1s.
5. Commit thẳng main JOHNTRAN-JS theo từng bước, không tạo nhánh.
6. Deploy thử + quét QR bằng tài khoản thật; user báo chỉnh sửa card sau.
7. Chỉ xóa file JS cũ khi phần Rust thay thế nó đã verify chạy được.
