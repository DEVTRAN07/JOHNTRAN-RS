# Sơ đồ cấu trúc — Bot Zalo JOHNTRAN bản Rust thuần

> Tài liệu này mô tả src THẬT trong repo, không phải thiết kế trên giấy.
> Cập nhật lần 3 ngày 2026-11-25 ~16:42 (sau snapshot 3: game nối router,
> anti đủ qr_scan/url_scan/ai_check, profile_card, update_report nối main,
> check + test toàn workspace xanh). Lần trước: dọn code trùng 2026-11-25.
> Mục tiêu không đổi: chuyển HOÀN TOÀN sang Rust, đủ 64 lệnh, **không đổi
> tên/bỏ/gộp lệnh nào**, card Canvas theo thiết kế mới, mọi phản hồi giữ
> nguyên nội dung/format như bản JS, chạy mượt.
> Repo đích: DEVTRAN07/JOHNTRAN-JS (làm tại chỗ, không tạo bot/repo mới).

## 0. Trạng thái hiện tại (đọc trước khi tin bất cứ mục nào dưới đây)

- Remote main hiện tại là **`8fb8bf83`** (WIP snapshot 3, 2026-11-25
  ~16:41, 104 file Rust) — toàn bộ tiến độ đến thời điểm này ĐÃ push.
  File md này nằm trong snapshot 3.
- Workspace Cargo duy nhất, **13 thành viên** (thêm `apps/john-tran-supervisor`,
  xem §4). Tổng **58.966 dòng Rust** (file `.rs` trong `crates/` + `apps/`).
- `cargo check --workspace` **PASS 0 lỗi** (2026-11-25 ~16:36, chỉ còn
  2 warning cũ ở `crates/jt-media/src/bin/autodown.rs`). `cargo test
  --workspace` **PASS toàn bộ, 0 failed** (chạy lại ~16:39 trên cây
  code cuối, tổng ~535 test: jt-anti 114, jt-canvas 56, jt-commands 192,
  jt-games 45, jt-zalo 38, jt-router 9, john-tran 15, supervisor 13...).
- Router đã nối xong 5 arm cuối (spam/spamsticker/stk/delmsg/autokick) +
  autodown/autosend/card **+ 4 arm game** (caro/noitu/sam/tlmn, kèm đường
  tin nhắn thường `handle_plain_message`) sang in-process. Chỉ còn
  **10 lệnh spawn binary** (xem §5.2), giảm từ 13.
- Module lệnh đã đăng ký đủ: `tiktok`, `eventcmds`, `themecmd`,
  `autocmds`, `metrics`, `autodown_event` (xem §4).
- **Đã có nhưng chưa nối dây vào listen**: client cache tin nhắn
  (`MessageCacheClient` — chưa có caller nào), pipeline kiểm tra anti
  (`jt-anti/src/handle.rs` + `ai_check.rs` + `qr_scan.rs` + `url_scan.rs`
  + `state.rs` — code đủ, listen chưa gọi). **Đã nối**: đếm topchat
  realtime (listen flush 2.5s).
- Supervisor `/update` đã có (`apps/john-tran-supervisor`); module bot
  đọc kết quả update (`apps/john-tran/src/update_report.rs`) **ĐÃ nối
  vào `main.rs`** (mod ở main.rs:11, gọi ở :176 sau login, trước listen).
- File JS cũ (745 file `.js` + package.json/package-lock.json/nodemon.json)
  vẫn còn trong repo — xóa bằng 1 lệnh git trên máy Mac của user sau khi
  pull snapshot 3 (connector GitHub không xóa hàng loạt được); giữ lại
  `docs/panel.js` (JS trình duyệt cho trang panel tĩnh, panel Rust chưa port).

## 1. Nguyên tắc thiết kế

1. **Một workspace Cargo duy nhất**, chia crate theo miền (domain), không chia theo file JS cũ.
2. **Lệnh là hàm Rust gọi in-process**: mỗi lệnh là `pub async fn <tên>(ctx: &CmdCtx<'_>) -> CmdReply`
   trong `jt-commands` (quy ước trong `crates/jt-commands/src/lib.rs`).
   `CmdCtx` mang thread_id, is_group, uid_from, args, config, thread_store,
   `bot: Option<&ZaloBot>`, started_at — và `mentions`, `quoted`
   (media tin được reply), `quoted_uid` do worker listen-pipeline bổ sung.
   Router đã truyền `EventFields` vào `CmdCtx` khi dispatch (xem §3.3).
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
                         │  - topchat: đếm tin │
                         │    realtime, flush  │
                         │    2.5s vào store   │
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
   │ (xem §5.1)       │ │ stats/jobs/...   │ │ tải media +      │
   │                  │ │ (xem §7)         │ │ cache media      │
   └────────┬─────────┘ └────────┬─────────┘ └────────┬─────────┘
            │                    │                    │
            │   ┌────────────────┴────────────────────┘
            │   │ 10 lệnh CÒN spawn binary (xem §5.2):
            │   │ tiktok, infofb, getavt, getvd, getvoice,
            │   │ vdgirl, girl, hon, adc, getlink — router
            │   │ chạy binary rồi parse JSON stdout
            │   │ (timeout 30s).
            ▼
   ┌────────────────────────────────────────┐
   │ jt-zalo send_message / send_sticker /  │
   │ send_voice / delete / undo / mentions  │
   │ (qua ZaloBot đã login, xem §3.1)       │
   └────────────────────────────────────────┘

   Chưa nối dây vào listen (phase sau):
   - jt-cache (MessageCacheClient đã có, chưa có caller —
     ghi tin cho delmsg/antirecall)
   - pipeline kiểm tra anti (jt-anti/src/handle.rs đã có,
     listen chưa gọi)
   - panel record (schedulePanelIncomingRecord)
   - kiểm tra nhóm đã /bot on (cờ bot_enabled đã có
     trong ThreadData, chưa kiểm tra ở listen)

   Đã nối dây:
   - topchat: listen đếm tin nhóm đã qua dedup, gom theo
     (thread, ngày VN, uid), flush 2.5s vào ThreadData
     (merge_topchat_counts, TopchatPending).

   Dịch vụ nền:
   - jt-store: Supabase PostgREST (bot_threads/bot_users/
     bot_metrics/bot_stats) + mirror JSON local
   - bridge (apps/john-tran/src/bin/bridge.rs): HTTP nội bộ
     :4317, /render → canvas-render, /image → image-proc,
     /media → media (spawn 3 binary jt-canvas/jt-media)
   - supervisor (apps/john-tran-supervisor): chạy bot làm
     tiến trình con; exit 2 → restart ngay; exit 3 → git
     pull + cargo build --release (nếu code đổi) + ghi
     data/update-result.json rồi restart (xem §3.6).
```

## 3. Thuật toán chính (đúng logic JS, viết lại bằng Rust)

### 3.1 Login + wrapper Zalo — `crates/jt-zalo/src/login.rs` + `client.rs` (1984 dòng)
```
1. Đọc account.json + cookie.json (nếu có) → login bằng cookie.
2. Cookie fail → login QR, tối đa 8 lần, backoff giữa các lần.
   QR base64 → lưu qr.png + phục vụ qua /qr của health server.
3. Login thành công → lưu lại account.json + cookie.json.
4. main.rs: health server chạy TRƯỚC khi login; sau login gắn ZaloBot
   vào router (set_bot) + set_config_path (main.rs:159-160); spawn
   bridge nếu có binary bridge.
5. Wrapper đã có trong client.rs (đọc từ source zalo-rs đúng pin
   Cargo.lock d2ba2818 — commit sửa lỗi đã push lên DEVTRAN07/Zalo-rs,
   test 38/38):
   send_message, send_message_with_mentions (mentionInfo là chuỗi JSON
   [{pos,len,uid}], chỉ có tác dụng ở nhóm), send_sticker,
   get_sticker_category_detail (+ helper extract/parse y hệt JS
   core/stickerStore.js), send_voice (cần voiceUrl đã upload) +
   upload_voice_url (upload .aac qua upload_attachment), delete_message
   (only_me=false; tin của bot → lỗi "use undo api instead"),
   undo_message (xóa tin của chính bot cho mọi người),
   remove_user_from_group (error_members rỗng = thành công),
   get_user_info, get_group_info, find_user, add_user_to_group,
   get_all_groups, send_card, send_video, send_link, add_reaction,
   upload_sticker_image + send_custom_sticker_url (sticker tự chế),
   fetch_zalo_media (chỉ host CDN Zalo), scan_url (POST scan-url cho
   anti kiểm tra link).
```

### 3.2 Listen — `apps/john-tran/src/listen.rs`
```
1. Mở WebSocket listen, nhận ListenerEvent.
2. Dedup theo cliMsgId (giữ tối đa 1000 id gần nhất).
3. old_messages: chỉ log, KHÔNG thực thi lại lệnh cũ.
4. Watchdog 30 PHÚT không có event thì cảnh báo (nhóm im lặng là
   bình thường; bản sơ đồ cũ ghi 30s là SAI — giữ 30 phút như JS).
5. Mất kết nối → reconnect 5s → 60s (CHƯA có jitter 15% như JS).
   3 lần fail liên tiếp → thoát mã 2 (để supervisor restart).
6. Mọi tin đến: parse EventFields (mentions/quoted/quoted_uid, đúng
   parse JS) → router xử lý lệnh → gửi lại qua jt-zalo.
7. Topchat: tin nhóm đã qua dedup tăng đếm (uid, ngày VN UTC+7),
   flush 2.5s vào ThreadData qua merge_topchat_counts.
```

### 3.3 Dispatch lệnh — `crates/jt-router/src/lib.rs` (3233 dòng)
```
1. Tin nhắn → tách prefix (mặc định "/") → tên lệnh.
2. resolve_alias() ngay sau khi tách lệnh, TRƯỚC mọi kiểm tra
   (disabled/admin/spam): tt/tik→tiktok, uid→id, lrc/loibaihat→lyric,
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
   Reply VẪN chỉ có 3 biến thể — CHƯA có biến thể đa file, nên
   /tiktok (gửi video + nhạc trong 1 tin như JS) vẫn phải spawn
   binary cũ; cần quyết định thêm Reply đa file hoặc gửi 2 tin.
5. Thoát process (restart exit 2, update exit 3): router KHÔNG exit
   ngay — hẹn thoát sau 1.5s để tin nhắn kịp gửi đi như JS.
6. Version đã sửa: upt/status/bot in "4.0.0" (không còn "1.2.0").
7. Game: 4 arm caro/noitu/sam/tlmn (lib.rs:876-879) gọi adapter mỏng
   trong fun.rs; tin nhắn thường (không prefix) đi qua
   `Router::handle_plain_message` (lib.rs:941) + cổng
   `active_game_for_message` (lib.rs:996, thứ tự cố định
   caro→noitu→sam→tlmn, 1 tin chỉ đi 1 game) để người chơi đánh cờ/
   nối từ/đánh bài bằng tin thường. listen.rs:224 đã đổi sang
   handle_plain_message cho nhánh tin không prefix.
```

### 3.4 Anti — `crates/jt-anti` (toggle xong, 2 bước gọi ngoài xong, pipeline code có nhưng chưa nối listen)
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
   Router ĐÃ nối hub + 22 toggle in-process.
3. Pipeline kiểm tra (crates/jt-anti/src/handle.rs, 3542 dòng):
   AntiFlags/AntiState, ViolationOutcome, register_violation (đếm vi
   phạm), record_reaction / record_sticker / record_spam,
   url_scan_cached/store — code đã có, nhưng listen CHƯA gọi
   (grep listen.rs = 0 hit "anti"). Nối vào listen là việc còn lại.
4. 2 bước gọi ngoài cho pipeline, đã có code + test (114/114):
   - ai_check.rs (595 dòng): kiểm duyệt ảnh OpenAI Moderations
     (omni-moderation-latest, timeout 8s, ngưỡng sexual mặc định 0.9)
     cho antinude/antisex — code có, chưa được gọi vì pipeline chưa nối.
   - qr_scan.rs (429 dòng): decode QR bằng rqrr + image (timeout 5s,
     tối đa 5MB, gọi trong spawn_blocking).
   - url_scan.rs (322 dòng): quét link qua wrapper jt-zalo `scan_url`
     (POST {service}/api/scan-url); link mời nhóm zalo.me/g unsafe ngay
     không cần quét.
   - state.rs (429 dòng): lưu bền AntiState (warnings/join_history)
     dưới key `anti_state:<thread_id>` qua trait AntiStateStore.
```

### 3.5 Game có state — `crates/jt-games`
```
- Một phòng game = một state machine gắn với threadId (nhóm).
- caro: bàn 16x16, thắng 5 liên tiếp, AI, solo/PvP, lượt 60s,
  lobby 5 phút, điểm sao, BXH (crates/jt-games/src/caro_cmd.rs).
  fun.rs::caro nay là adapter mỏng gọi CaroHandler (đã gộp xong,
  không còn 2 bản trùng). /caro on|off vẫn chặn với câu báo thật
  vì ThreadData chưa có cờ caro_enabled.
- noitu/sam/tlmn: lớp lệnh riêng noitu_cmd.rs / sam_cmd.rs /
  tlmn_cmd.rs; fun.rs là adapter mỏng cho cả 3 (fun.rs chỉ còn
  685 dòng sau khi gộp). Router ĐÃ nối 4 arm + đường tin nhắn thường
  (xem §3.3 mục 7) — game chơi được bằng cả lệnh lẫn tin thường.
- State chỉ trong bộ nhớ (restart mất ván); chưa trừ/cộng ví xu thật
  (settlement chỉ tính sổ); Canvas game đã có renderer và render.rs
  đã xanh nên chạy được (xem §7).
- Còn thiếu: timer hết lượt ở router (effect Schedule* chỉ ghi deadline
  vào store), ví xu thật, cờ bật/tắt game theo nhóm.
```

### 3.6 Lệnh thường — `crates/jt-commands`
```
- Mỗi lệnh: parse args → gọi API (jt-zalo / jt-music / jt-media / jt-store)
  → format câu trả lời Y HỆT bản JS → gửi.
- Lệnh Canvas (menu/card/stats/jobs/welcome): lấy dữ liệu → jt-canvas
  vẽ theo thiết kế mới (§7) → gửi ảnh; lỗi vẽ → trả text dự phòng
  đúng nhánh catch của JS.
- restart (alias rs, role 2): trả lời "Tiến hành khởi động lại bot"
  rồi exit(2). Supervisor thấy exit 2 → restart ngay.
- update (alias up/capnhat, role 2): KHÔNG git pull trong bot — ghi
  data/update-request.json {id, botName, threadId, threadType, createdAt}
  rồi exit(3). Supervisor (apps/john-tran-supervisor/src/lib.rs,
  decide_after_exit): exit 3 → git pull (+ cargo build --release nếu
  code đổi) → ghi data/update-result.json {status, updated, ...} →
  restart bot. Bot đọc kết quả khi khởi động lại qua
  apps/john-tran/src/update_report.rs — **ĐÃ nối vào main.rs:176**
  (sau login, trước listen: đọc file, gửi báo cáo về nhóm yêu cầu,
  xóa file khi xong).
- reloadconfig (alias reset/reboot, role 2): load lại config.yml thật.
```

## 4. Cấu trúc file/folder THẬT (sau đợt nối dây 2026-11-25)

Workspace root `Cargo.toml`: **13 thành viên**, resolver 2, release
opt-level 2, lto thin, codegen-units 1, strip. Không còn thư mục
`core/`, `plugins/`, `utils/` kiểu JS trong phần Rust — nhưng file JS
cũ vẫn còn nguyên trong repo (chưa xóa, xem §0).

| File Rust thật | JS cũ tương ứng | Chứa gì |
|---|---|---|
| `apps/john-tran/src/main.rs` | `JohnTran.js` + `index.js` | Entry: config → health trước login → cookie login / QR tối đa 8 lần → Supabase sync → `listen::serve`; set_bot + set_config_path (dòng 159-160); spawn `bridge` nếu có; update_report nối ở :176 (đọc data/update-result.json sau login, báo về nhóm trước listen) |
| `apps/john-tran/src/listen.rs` | `core/listen.js` (965 dòng) | Vòng listen (§3.2) + đếm topchat realtime (flush 2.5s). Chưa có hook jt-cache/anti/panel/bot-on |
| `apps/john-tran/src/health.rs` | (mới) | Health server `$PORT` mặc định 8000: `/health`, `/qr`, `/` |
| `apps/john-tran/src/update_report.rs` | `core/runtime/updateReport` | Đọc `data/update-result.json` khi bot khởi động, báo kết quả update về nhóm — **ĐÃ nối vào main.rs:176** (đọc + gửi báo cáo + xóa file) |
| `apps/john-tran/src/bin/bridge.rs` | (mới) | HTTP nội bộ :4317: `/render` → canvas-render, `/image` → image-proc, `/media` → media |
| `apps/john-tran-supervisor/src/main.rs` + `lib.rs` | (mới — supervisor cho /update) | Chạy bot làm tiến trình con. `decide_after_exit`: exit 2 → Restart, exit 3 → Update (git pull + cargo build --release nếu code đổi + ghi `data/update-result.json`), mã khác → Exit theo mã, bị kill bởi signal → Exit(1). Chạy bằng `cargo run -p john-tran-supervisor -- /path/to/repo` hoặc env `JT_REPO_DIR` / `JT_BOT_BIN` |
| `crates/jt-zalo/src/lib.rs` | `Zalo-Client` (thư viện ngoài) | Re-export client API (gồm cả response type mới: Delete/Undo/RemoveUser/SendSticker/SendVoice...) |
| `crates/jt-zalo/src/login.rs` | `core/login.js` | Login cookie/QR, lưu account+cookie |
| `crates/jt-zalo/src/client.rs` (1984 dòng) | zalo-client calls rải rác | Tất cả wrapper §3.1 (send/mention/sticker/voice/delete/undo/kick/card/video/link/reaction/scan_url...) |
| `crates/jt-config/src/lib.rs` (953 dòng) | `config.yml` parse rải rác | Load config đủ field: privacy.allowed_hosts, music.*, services.*, panel.*, admin.users, check_update, logging_level; env override `JT_<SECTION>__<KEY>` thắng file; đọc `.env` cạnh config.yml |
| `crates/jt-router/src/lib.rs` (3233 dòng) | `core/handle/handleCommand.js` | Toàn bộ router: alias, role, cooldown, spam guard, in-process arms (gồm 4 arm game + đường tin nhắn thường) + spawn binary (§5) |
| `crates/jt-store/src/lib.rs` | `supabase/*` | Store + ThreadData (20 cờ anti + bot_enabled + event_welcome... + topchat_counts/topchat_date) |
| `crates/jt-store/src/cache.rs` | (mới) | LRU cache thật (get/put/evict) |
| `crates/jt-store/src/json.rs` | (mới) | Mirror JSON local |
| `crates/jt-store/src/metrics.rs` | (mới) | Đếm metric |
| `crates/jt-store/src/supabase.rs` | `core/storage/supabase.js` | PostgREST thật: sync 4 bảng, set/delete chỉ Ok khi remote nhận |
| `crates/jt-store/src/threads.rs` | (mới) | get_data ThreadData |
| `crates/jt-store/src/users.rs` | (mới) | is_admin qua key `admin:<uid>` |
| `crates/jt-cache/src/main.rs` (952 dòng) | `rust/message-cache` + `utils/messageCache.js` | **Binary worker** stdin/stdout JSON, cache 50k tin, flush file. Op: batch/upsert/delete/flush/stats + **`query`** (mới: lọc theo thread → người gửi → cửa sổ thời gian → dedup cliMsgId → mới→cũ, limit mặc định 100, tối đa 1000; khớp `get_recent_messages` trong eventcmds.rs). KHÔNG phải lib |
| `crates/jt-cache/src/client.rs` (849 dòng) + `lib.rs` | (mới) | **Client library** `MessageCacheClient`: spawn worker, `upsert`/`upsert_one` fire-and-forget (op batch/upsert, không chờ xác nhận), `delete`, `query`, `flush`, `stats`, tự restart worker tối đa 3 lần, timeout 5s/request. CHƯA có caller nào dùng (router/listen chưa nối) |
| `crates/jt-music/src/lib.rs` | `core/music/*` | MusicEngine + Pending |
| `crates/jt-music/src/command.rs` | `core/music/*` | parse_args, MusicAction |
| `crates/jt-music/src/models.rs` | `core/music/*` | pick_prompt, track_card, track_header |
| `crates/jt-music/src/soundcloud.rs` (754 dòng) | `core/music/soundcloud.js` | SoundCloud search/resolve/download |
| `crates/jt-media/src/lib.rs` | — | Khai báo module lib: http_client, image_proc, media, cache, sticker_composite |
| `crates/jt-media/src/cache.rs` | (mới) | `MediaCache`: cache file trên đĩa theo hash URL, TTL 24h, giới hạn 500MB (dọn file cũ nhất), `lookup`/`store`. Đã nối vào `tiktok.rs` (trúng cache → caption "(cache)") |
| `crates/jt-media/src/http_client.rs` | http-client cũ | HttpClient allowlist host + DoH (lib; binary đã xóa vì không còn ai gọi) |
| `crates/jt-media/src/image_proc.rs` | image-proc cũ | resize/round/crop/thumbnail (lib; binary giữ vì bridge /image còn gọi) |
| `crates/jt-media/src/media.rs` (89 dòng) | media cũ | **Engine ffmpeg**: Spec + run (convert_framed, convert_static, probe, thumbnail). KHÁC với jt-commands/src/media.rs (xem §6.2) |
| `crates/jt-media/src/sticker_composite.rs` (701 dòng) | `core/stk/*` + `native/sticker-rs` | Ghép ảnh sticker /stk: avatar tròn 240px + khung 288px, xuất WebP (thang quality, tối đa 480KiB). Đường FFmpeg cho ảnh động/video CHƯA port — router chưa nối chuỗi ProcessStk |
| `crates/jt-canvas/src/lib.rs` | — | Re-export render |
| `crates/jt-canvas/src/render.rs` (5797 dòng) | `core/canvas/*.js` | dispatch theo spec `"type"` (xem §7). Đã xanh: renderer game + profile_card đều biên dịch được |
| `crates/jt-canvas/src/profile_card.rs` (465 dòng) | `core/canvas/profileCard.js` | Renderer thẻ hồ sơ /card: header JOHNTRAN / MEMBER IDENTITY, hero avatar tròn 132px + tên + link, lưới chi tiết 2 cột (tối đa 8 rows), key dispatch `"profile_card"` (khác `"card"` generic) — dispatch ở render.rs:253 |
| `crates/jt-canvas/src/theme.rs` (1468 dòng) | `core/canvas/brandTheme.js` + `themeBackgrounds.js` | aurora_palette (accent `#62dcff`) + `BACKGROUNDS` (3 ảnh, có URL) + `read_theme_selection` / `load_theme_photo`. **Đã gộp xong**: themecmd.rs dùng chung `jt_canvas::theme`, không còn 2 bản trùng |
| `crates/jt-canvas/src/menu_icons.rs` | `core/canvas/menuIcons.js` | Icon danh mục menu |
| `crates/jt-canvas/src/ui_core.rs` + `ui_core/{styled,music_ui,reply}.rs` | (cũ) | StyledText, search_list, now_playing |
| `crates/jt-canvas/src/bin/canvas-render.rs` | (mới) | Công cụ dev: đọc spec JSON stdin → PNG stdout; bridge /render cũng gọi nó |
| `crates/jt-commands/src/lib.rs` (953 dòng) | `plugins/commands/` | Registry + quy ước CmdCtx/CmdReply + `Mention`/`QuotedMedia`/`EventFields` duy nhất (đã gộp 3 bản trùng về 1). Module đã đăng ký: admin, autocmds, autodown_event, eventcmds, fun, media, metrics, music, syscmds, system, themecmd, tiktok (stub `anti.rs` đã xóa, xem §6.1) |
| `crates/jt-commands/src/admin.rs` (3034 dòng) | admin/adduser/bot/restart/update/reloadconfig + cmd/events | Nhóm quản trị (trả AdminStep để router diễn giải). Đã nối đủ 9 biến thể AdminStep mới (events/admin) |
| `crates/jt-commands/src/autocmds.rs` (2167 dòng) | spam/spamsticker/stk/autodown/autosend | Nhóm tự động/spam (AutoStep). Router ĐÃ nối in-process |
| `crates/jt-commands/src/eventcmds.rs` (1617 dòng) | delmsg/autokick | delmsg (query cache, xóa theo msgId/cliMsgId) + autokick (EventStep). Router ĐÃ nối in-process |
| `crates/jt-commands/src/fun.rs` (685 dòng) | caro/noitu/sam/tlmn | Adapter mỏng cho 4 game gọi jt-games (đã gộp xong, không còn bản trùng); router đã nối arm + tin nhắn thường |
| `crates/jt-commands/src/media.rs` (1573 dòng) | getavt/getlink/getvd/getvoice/girl/hon/vdgirl/infofb/adc | Nhóm media in-process (9 lệnh). Router CHƯA nối dây — vẫn spawn bin (§5.2) |
| `crates/jt-commands/src/metrics.rs` | (mới) | `Metrics` (record_command/latency/message/music/tts/ai) + đếm topchat (`TopchatPending`, `merge_topchat_counts`). Topchat ĐÃ nối vào listen; `record_command` router CHƯA gọi |
| `crates/jt-commands/src/music.rs` (448 dòng) | lyric/noi (+ scl qua jt-music) | lyric (LRCLIB) + noi (Google TTS). Router ĐÃ nối in-process |
| `crates/jt-commands/src/syscmds.rs` (2112 dòng) | id/menu/stats/topchat/jobs/card/welcome | Nhóm hệ thống (menu_spec đúng thiết kế mới; stats/jobs/topchat cần snapshot từ router) |
| `crates/jt-commands/src/system.rs` | status | Lệnh status (main chat giữ): metrics /proc, spec status, render Aurora 1280×896 |
| `crates/jt-commands/src/themecmd.rs` (974 dòng) | theme + themeBackgrounds | Lệnh /theme: chỉ chọn ẢNH (1/2/3/random/next/reset), selection.json, tải ảnh ≤8MB timeout 8.5s, không chặn chờ tải. Đã đăng ký module; router ĐÃ nối (alias menutheme/doimau/wallpaper) |
| `crates/jt-commands/src/tiktok.rs` (745 dòng) | tiktok + core/tiktok.js | TikTok qua tikwm (chain www→api), tải video + nhạc 1 tin, dùng MediaCache. Đã đăng ký module; router CHƯA nối (vẫn spawn bin vì thiếu Reply đa file) |
| `crates/jt-anti/src/lib.rs` | `core/anti.js` + `plugins/commands/anti*.js` | Re-export features/hub/toggle/handle/state/ai_check/qr_scan/url_scan |
| `crates/jt-anti/src/ai_check.rs` (595 dòng) | anti.js (moderateImage) | Kiểm duyệt ảnh OpenAI Moderations cho antinude/antisex (model omni-moderation-latest, timeout 8s, ngưỡng sexual mặc định 0.9) — code có, chưa được gọi vì pipeline chưa nối listen |
| `crates/jt-anti/src/qr_scan.rs` (429 dòng) | anti.js (decodeQrFromImageBuffer) | Decode QR bằng rqrr + image (timeout 5s, tối đa 5MB, gọi trong spawn_blocking) |
| `crates/jt-anti/src/url_scan.rs` (322 dòng) | anti.js (api.scanURL) | Quét link qua wrapper jt-zalo `scan_url`; link mời nhóm zalo.me/g unsafe ngay không cần quét |
| `crates/jt-anti/src/state.rs` (429 dòng) | `core/protectionState.js` | Lưu bền AntiState (warnings/join_history) dưới key `anti_state:<thread_id>` qua trait AntiStateStore |
| `crates/jt-anti/src/features.rs` | antiToggle.js | Bảng 22 toggle (name/key/label/detail/usage) |
| `crates/jt-anti/src/hub.rs` | anti.js (hub) | plan_hub, MENU_ITEMS, build_menu_text |
| `crates/jt-anti/src/toggle.rs` | antiToggle.js | plan_toggle (đúng luồng JS: nhóm-only → QTV → trạng thái → chặn quyền bot → chặn AI key → lưu cờ → notice) |
| `crates/jt-anti/src/handle.rs` | `core/anti.js` (handleAntiEvent) | Pipeline kiểm tra: AntiFlags/AntiState, ViolationOutcome, register_violation, record_reaction/sticker/spam, url_scan — code có, CHƯA nối vào listen |
| `crates/jt-games/src/lib.rs` (4866 dòng) | caro/noitu/sam/tlmn | Engine 4 game (state machine) |
| `crates/jt-games/src/caro_cmd.rs` (1753 dòng) | `plugins/commands/caro.js` | Lớp lệnh /caro đầy đủ (solo/pvp/join/bxh/reset/on/off, sao, timeout) |
| `crates/jt-games/src/noitu_cmd.rs` + `sam_cmd.rs` + `tlmn_cmd.rs` | `plugins/commands/noitu.js` / `sam.js` / `tlmn.js` | Lớp lệnh 3 game còn lại (khai mod trong lib.rs); router đã nối arm + tin nhắn thường qua adapter fun.rs |

### Quy tắc đặt tên
- Crate: tiền tố `jt-` + tên miền (`jt-zalo`, `jt-router`, `jt-anti`...).
- Binary: `apps/john-tran` — tên bot giữ nguyên `john-tran`; supervisor là `apps/john-tran-supervisor` (crate `john-tran-supervisor`).
- Module lệnh: gom theo nhóm chức năng, không phải 1 file/lệnh như JS.
- File: `snake_case.rs`; struct/fn: `PascalCase`/`snake_case` theo chuẩn Rust.

## 5. Lệnh nào in-process, lệnh nào còn spawn binary (phần user phàn nàn "src trùng")

### 5.1 Đã in-process (router gọi hàm Rust trực tiếp, không spawn)

| Lệnh | Ở đâu | Ghi chú |
|---|---|---|
| scl / music / nhac | jt-music (MusicEngine) | search/resolve/download SoundCloud |
| lyric (+ loibaihat/lrc) | jt-commands/src/music.rs `run_lyric` | LRCLIB, timeout 15s, 2 lần thử |
| noi (+ tts/doc) | jt-commands/src/music.rs `run_noi` | Google TTS, chunk ≤180 ký tự, tối đa 900; voice gửi qua `upload_voice_url` + `send_voice` |
| status (+ tinhtrang/system) | jt-commands/src/system.rs + jt-canvas | spec status → render_png Aurora; version 4.0.0 |
| menu / help | syscmds `menu_spec` (Canvas) | menu_spec đúng thiết kế mới (10 thẻ kính mờ); router đã nối sang renderer menu mới |
| id, upt, stats, topchat, jobs, card, welcome | jt-commands/src/syscmds.rs | upt in 4.0.0; stats/topchat/jobs cần snapshot (topchat đã có đếm thật từ listen; stats cần `record_command` — router chưa gọi) |
| restart, adduser, bot, update, reloadconfig | jt-commands/src/admin.rs (AdminStep) | role 2; restart exit 2, update exit 3 (§3.6) |
| cmd, events, admin | jt-commands/src/admin.rs | 9 biến thể AdminStep mới đã nối đủ |
| anti (hub) + 22 toggle | jt-anti (plan_hub/plan_toggle) | chỉ ghi cờ ThreadData, chưa có pipeline kiểm tra ở listen |
| theme (+ menutheme/doimau/wallpaper) | jt-commands/src/themecmd.rs | chỉ chọn ảnh nền, không chọn màu |
| spam, spamsticker, stk | jt-commands/src/autocmds.rs | AutoStep; job runner spam/sticker dùng `send_message_with_mentions` / `send_sticker` — router đã nối arm, job runner chạy theo tick |
| delmsg, autokick | jt-commands/src/eventcmds.rs | delmsg dùng op query của jt-cache + `delete_message`/`undo_message`; autokick dùng `remove_user_from_group` |
| caro, noitu, sam, tlmn | jt-commands/src/fun.rs (adapter) + jt-games | 4 arm router + đường tin nhắn thường `handle_plain_message`; chơi được bằng cả lệnh lẫn tin thường |
| autodown, autosend | jt-commands/src/autocmds.rs | chỉ phần lệnh (bật/tắt/status). Pipeline autodown event đã có file (`autodown_event.rs` 2019 dòng, đã đăng ký module) nhưng CHƯA nối vào listen/router; autosend tick 60s chưa có |

### 5.2 Còn spawn binary (router `run_binary`, timeout 30s, parse JSON stdout)

Còn **10 lệnh / 7 điểm gọi** (giảm từ 13 lệnh). Bản in-process đã có cho
9/10 lệnh này trong jt-commands (media.rs) nhưng router VẪN gọi binary
cũ — phải nối dây router sang hàm in-process TRƯỚC, rồi mới xóa binary.

| Lệnh | Router gọi | Bản in-process đã có (chưa nối dây) |
|---|---|---|
| tiktok | `run_binary("tiktok", ...)` (lib.rs:529) | jt-commands/src/tiktok.rs `run_tiktok` — CHƯA nối được vì `Reply` chưa có biến thể đa file (JS gửi video + nhạc trong 1 tin) |
| infofb | `run_binary("infofb", ...)` (lib.rs:538) | jt-commands/src/media.rs `run_infofb` |
| getavt | `run_binary("getavt", ...)` (lib.rs:577) | jt-commands/src/media.rs `run_getavt` |
| getvd / getvoice / vdgirl | `run_binary(&cmd)` (lib.rs:586) | jt-commands/src/media.rs (3 hàm) |
| girl / hon | `run_binary(&cmd)` (lib.rs:592) | jt-commands/src/media.rs (2 hàm) |
| adc | `run_binary("adc", ...)` (lib.rs:604) | jt-commands/src/media.rs `run_adc` |
| getlink | `run_binary("getlink", ...)` (lib.rs:613) | jt-commands/src/media.rs `run_getlink` |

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

## 6. Ba chỗ tưởng trùng tên (đã kiểm tra)

### 6.1 `crates/jt-commands/src/anti.rs` vs crate `jt-anti` — ĐÃ XÓA XONG
- `anti.rs` (2 dòng comment, stub giữ chỗ từ lúc dựng khung) **đã xóa
  2026-11-25**, cùng dòng khai báo `pub mod anti;` trong lib.rs và dep
  `jt-anti` thừa trong `crates/jt-commands/Cargo.toml`. `grep` xác nhận
  không còn tham chiếu nào tới nó; `cargo check -p jt-commands` pass.
  Mọi logic anti thật nằm ở crate `jt-anti`
  (features/hub/toggle/handle/state/ai_check/qr_scan/url_scan) và
  router gọi thẳng `jt_anti::*`.

### 6.2 `crates/jt-media/src/media.rs` vs `crates/jt-commands/src/media.rs`
- Hai tầng khác nhau thật, giữ cả hai:
  - `jt-media/src/media.rs` (89 dòng) = **engine ffmpeg**: `Spec` + `run()`
    (convert_framed, convert_static, probe, thumbnail). Dùng bởi binary
    `media` mà bridge /media spawn.
  - `jt-commands/src/media.rs` (1573 dòng) = **lớp lệnh**: 9 hàm lệnh
    (getavt, getlink, getvd, getvoice, girl, hon, vdgirl, infofb, adc).
    Nó chỉ dùng jt-media ở mức tài sản (`include_str!` hon.json), còn
    HTTP/ffmpeg thì tự làm (getvoice tự gọi ffprobe/ffmpeg trong
    `spawn_blocking`).
- Nợ nhỏ ghi nhận: getvoice tự gọi ffmpeg thay vì dùng lại
  `jt-media::media::run` (op khác nhau: transcode audio vs convert
  ảnh) — gộp sau nếu cần, không phải trùng logic y hệt.

### 6.3 Theme: 2 bản selection/backgrounds — ĐÃ GỘP XONG
- Trước đây `jt-canvas/src/theme.rs` và `jt-commands/src/themecmd.rs`
  mỗi bên tự định nghĩa 1 bản. Nay chỉ còn 1 bản chuẩn trong
  `jt_canvas::theme` (`BACKGROUNDS` kèm URL, `read_theme_selection`,
  `load_theme_photo`); `themecmd.rs` import dùng chung
  (`use jt_canvas::theme::{BACKGROUNDS, ...}`).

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
- Dispatch trong `jt-canvas/src/render.rs` (5797 dòng) đã đủ loại:
  `menu/menu_grid`, `vip/vip-card`, `card`, `profile_card`,
  `music-grid/search_grid`, `music-nowplaying/now_playing`,
  `welcome/goodbye`, `theme/theme-settings`, `status`, `stats`, `jobs`,
  `events`, `admin`, `bot-groups`, `topchat`, `caro`, `sam`, `tlmn`,
  `noitu-guide`, `ghepchu` — renderer game + profile_card đều đã có mặt
  trong dispatch và crate đã xanh (test jt-canvas 56/56). Key
  `"profile_card"` khác `"card"` generic (thẻ Anti-Guard); avatar URL
  Zalo không vẽ được ảnh thật (jt-canvas không tải HTTP) — router muốn
  ảnh thật phải tải trước rồi đưa đường dẫn local vào spec.
- Chậm: render gallery theme ở profile debug mất ~65s lần đầu (~33s
  lần sau) do load font + vẽ — tiêu chí <1s cho thẻ gallery cần đo lại
  ở bản release + cache font.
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
  Còn **10 lệnh VẪN spawn binary** (§5.2, giảm từ 13) — mỗi lần gọi là
  1 process + timeout 30s. Nối nốt 10 lệnh này là việc còn lại quan
  trọng nhất của router.
- **Tái sử dụng kết nối**: một WebSocket Zalo duy trì, HTTP client pool
  chung (`reqwest::Client` trong Router), không mở kết nối mới mỗi lệnh.
- **Cache**: menu text, avatar, kết quả SoundCloud (theo `cache_ttl`),
  theme — cache trong bộ nhớ, chỉ gọi lại khi hết hạn. MediaCache mới
  (jt-media/src/cache.rs, TTL 24h, 500MB) đã nối vào /tiktok; /tiktok
  trúng cache trả caption "(cache)".
- **Ghi store bất đồng bộ**: ghi Supabase/topchat chạy nền có retry,
  không nằm trên đường trả lời. Upsert cache tin nhắn là fire-and-forget.
- **Đo latency từng bước** của pipeline (như bản JS đã làm). `Metrics`
  đã có (`record_command`...), nhưng router chưa gọi — stats chưa có
  số liệu thật.
- **Nhanh hơn nhờ code, không nhờ cắt nội dung**: phản hồi giữ nguyên
  nội dung và format như JS.

## 9. Việc còn lệch so với sơ đồ này (todo, không giấu)

1. **Router còn 10 lệnh spawn binary** (§5.2) — media 9 lệnh + tiktok.
   Tiktok cần quyết định: thêm biến thể `Reply` đa file hay gửi 2 tin.
2. **Chưa nối dây vào listen**: `MessageCacheClient` (chưa có caller),
   pipeline kiểm tra anti (code đủ trong jt-anti: handle/ai_check/
   qr_scan/url_scan/state — cần AntiStateStore + thực thi AntiAction +
   3 vòng resume NeedUrlScan/NeedAiCheck/NeedQrDecode), panel record,
   kiểm tra nhóm đã /bot on. (Topchat ĐÃ nối.)
3. **Autodown event pipeline** (`autodown_event.rs` 2019 dòng, đã đăng ký
   module) chưa nối vào listen/router — router cần giữ 1 AutodownEventState
   + MediaCache + reqwest client, thực thi các step, xóa temp_dir sau
   SendMedia. **Autosend tick 60s** cũng chưa có.
4. **Stats chưa có số liệu thật**: router chưa gọi `Metrics::record_command`;
   /topchat cần enrich tên/avatar (builder để trống).
5. **File dài chờ tách** (chỉ tách sau khi các worker xong, tránh đụng):
   render.rs 5797 dòng, jt-games lib.rs 4866, admin.rs 3034, router
   lib.rs 3233, autocmds.rs 2167, syscmds.rs 2112, jt-zalo client.rs
   1984, caro_cmd.rs 1753, jt-commands media.rs 1573, theme.rs 1468,
   jt-commands lib.rs 953, fun.rs 685 (đã gộp).
6. **Render gallery theme chậm ở debug** (~65s lần đầu, ~33s lần sau) —
   đo lại ở bản release + cache font/background đã resize.
7. **Chưa làm**: panel web bằng Rust (hiện chỉ có `docs/panel.html` +
   `docs/panel.js` chạy trong trình duyệt), reconnect chưa có jitter
   15%, old_messages chưa lọc theo timestamp.
8. **Chưa verify**: QR login thật chỉ test được trên máy Mac của user với
   tài khoản Zalo thật (sandbox reqwest tới id.zalo.me lỗi, curl thì được
   qua proxy). User không dùng Render nữa — chạy trên macOS + Android
   (Termux) luân phiên, không cùng lúc.
9. **Game**: ThreadData chưa có cờ caro_enabled/noitu_enabled/tlmn_enabled
   nên /caro|nt|tlmn on|off vẫn chặn với câu báo thật; game chưa có ví xu
   thật, chưa có timer hết lượt ở router.
10. **Zalo-rs còn thiếu**: ~80 endpoint chưa có make_url (chỉ 5 endpoint bot
    dùng + upload đã sửa ở commit d2ba2818); gap nhỏ: qmsgAttach khi quote
    trong nhóm, luồng gửi GIF chuyên biệt.
11. **Xóa cây JS cũ**: 745 file `.js` + package.json/package-lock.json/
    nodemon.json (trừ `docs/panel.js`) — xóa bằng 1 lệnh git trên máy Mac
    của user sau khi pull snapshot 3 (connector GitHub không xóa hàng loạt
    được).
12. **/stk ProcessStk chưa nối**: composite tĩnh đã có
    (sticker_composite.rs 701 dòng); router cần nối chuỗi resolve nguồn →
    tải khung → compose → upload → gửi; đường FFmpeg cho ảnh động/video
    chưa port.
13. **Thiếu field ThreadData**: auto_kick/autodown/auto_send (router đang
    ghi JSON thô); banner main.rs vẫn in v1.2.0 (chỉ text khởi động);
    /id trả text thay vì contact card (chưa nối send_card).

## 10. Thứ tự làm tiếp

1. Xóa cây JS cũ bằng 1 lệnh git trên máy Mac của user (pull snapshot 3
   trước; trừ `docs/panel.js`).
2. Đóng gói cho macOS (cargo build --release, Xcode CLT cho libwebp-sys,
   `brew install ffmpeg`) + quét QR thật bằng tài khoản Zalo của user;
   user báo chỉnh sửa card sau.
3. Nối `MessageCacheClient` + pipeline anti vào listen (AntiStateStore +
   thực thi AntiAction + 3 vòng resume); nối autodown event pipeline +
   autosend tick.
4. Router gọi `Metrics::record_command` để /stats có số liệu thật; nối nốt
   10 lệnh spawn (§5.2) sang in-process; quyết định Reply đa file cho
   /tiktok.
5. Nối chuỗi /stk ProcessStk (composite → upload → gửi); timer hết lượt
   game; ví xu thật; cờ bật/tắt game theo nhóm.
6. Panel web bằng Rust; sweep ~80 endpoint zalo-rs thiếu make_url.
7. Đo latency từng lệnh với tiêu chí <1s (đo cả bản release); commit thẳng
   main theo từng bước, không tạo nhánh.
