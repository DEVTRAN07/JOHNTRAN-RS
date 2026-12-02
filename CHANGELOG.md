# CHANGELOG

## [Chưa phát hành] — Dọn dẹp repo, bỏ tiền tố `jt-`, viết lại tài liệu

### Lệnh mới — 2026-12-01
- Thêm `/ve <mô tả>` (alias `vẽ`, hiển thị menu `vẽ`, role 0): vẽ tranh bằng AI (OpenAI Images, dall-e-3, key `OPENAI_API_KEY` trong .env), trả thẻ Canvas `media-card` chứa ảnh đã vẽ; tạo ảnh chạy task nền (vượt timeout 25s của đường lệnh), reaction ⏳ lúc chờ, ✅/❌ khi xong; registry 75 lệnh, menu 74 lệnh.

### Runtime & performance — 2026-11-28
- Làm ấm SoundCloud client_id sau khi đăng nhập để truy vấn đầu tiên không
  phải chờ dò client_id (commit `f02a2b9`).
- Cô lập file tạm khi nhiều tác vụ STK cùng tạo preview/khung bằng PID +
  bộ đếm nguyên tử; bổ sung regression test cho đường dẫn file tạm trùng.
- Xóa bộ dispatch binary cũ khỏi router: 10 lệnh media từng chạy riêng đã
  được nối trực tiếp vào handler Rust; giữ các binary tiện ích độc lập.
- Đồng bộ README và ghi chú crate theo trạng thái thật: 73 lệnh registry,
  14 workspace members, queue/ACK listener, Anti, AutoSend, media và delmsg.
- Nối `/jobs` với atomic telemetry của listener: slot đang bận, pending
  tách riêng giữa command queue và plain/game FIFO, số worker nhóm; thẻ
  hiển thị capacity đúng theo từng queue. Bổ sung regression tests cho
  counter và cách định dạng capacity; nhãn/timing từng job vẫn chưa có.
- Xóa task ACK phụ 550 ms không được hủy sau khi final reply đã gửi;
  giữ một đường ACK race ở mốc 250 ms để tránh tin tiến độ trùng và API call thừa.
- ACK sớm không đồng nghĩa tác vụ media/AI hoàn tất dưới 1 giây.

### Removed
- Xóa 701 file không dùng nữa: `app/` (TypeScript), `core/` (catalog STK
  đã nhúng vào code), `plugins/`, `src/` (200 ảnh khung STK ~203 MB, tải
  từ raw GitHub lúc chạy), `native/` (workspace N-API cũ, logic đã port
  sang crate mới), `vendor/` (SDK Zalo bản JS), `reference-images/`,
  `.kilo/`, `deploy/`, `render.yaml` (đã bỏ Render), `tsconfig.json`,
  `ARCHITECTURE_COMPLETE.md` và 14 file `.md` cũ trong `docs/`
  (kiến trúc V5/V6/V7, lộ trình migration, tài liệu game `/tutien`
  chưa từng có trong 64 lệnh).
- Xóa 42 file `.md` không cần thiết (xem `DELETE-LIST.md` trong bản nháp
  dọn dẹp); chỉ giữ 10 file `.md` thật sự cần.

### Changed
- Bỏ tiền tố `jt-` khỏi tên crate: `crates/jt-commands` → `crates/commands`,
  `jt-router` → `router`, `jt-zalo` → `zalo`, `jt-games` → `games`,
  `jt-canvas` → `canvas`, `jt-music` → `music`, `jt-media` → `media`,
  `jt-anti` → `anti`, `jt-cache` → `cache`, `jt-store` → `store`,
  `jt-config` → `config`. Binary `jt-message-cache` → `message-cache`.
  Không trùng tên với dependency `zalo-rs` upstream.
- `docs/DATA_MODEL_V5.md` đổi tên thành `docs/DATA_MODEL.md`.
- `Dockerfile`: bỏ nhắc Render, bỏ tên binary đã xóa khỏi danh sách copy.

### Docs
- Viết lại `README.md` và `docs/ARCHITECTURE.md` cho dễ hiểu: câu ngắn,
  mỗi crate 1–2 dòng, sơ đồ luồng có hiệu ứng chạy (`docs/flow.html`),
  chi tiết kỹ thuật dồn xuống mục tham khảo ở cuối file.
- Viết lại `docs/AUTO-UPDATE.md` (theo supervisor Rust),
  `docs/SUPABASE_SETUP.md` (bỏ `npm`/Render/Panel),
  `docs/DATA_MODEL.md`, `docs/STK-DECORATIONS-API.md` (bỏ nhắc Render).


## [4.0.0] — 2026-11-11

### Security
- Removed the committed default Panel credential; public binds now fail closed unless `PANEL__TOKEN` is configured with at least 32 characters.
- Panel API, QR and Prometheus metrics require `Authorization: Bearer`; query-string token authentication is removed.
- Dashboard tokens are session-scoped in the browser; the internal bot bridge now uses a separate `BRIDGE_TOKEN`.
- Replaced wildcard CORS with an explicit `panel.allowed_origins` allowlist.

### Runtime & cache
- Aligned `npm start`, `npm run dev`, `start:prod` and package entry point with the supervisor `index.js`.
- Aligned Render and CI with Node 22; added the Node engine requirement.
- Local media-cache reads validate size, checksum and content-derived key; writes publish via temporary files and rename.
- Corrected `MEDIA_CACHE_TTL_*` handling to interpret documented environment values as seconds.

### Tests
- Added focused test coverage for Panel token validation and media-cache corruption/expiry.
- Added `npm test` to the GitHub Actions test job.

## [1.2.0] — 2026-11-08

### Added
- DNS-over-HTTPS fallback in `core/http` + `core/http/dns.js` — bypasses system DNS failures (NXDOMAIN) by connecting to DoH resolvers via hardcoded IPs (Cloudflare 1.1.1.1/1.0.0.1, Google 8.8.8.8/8.8.4.4). Affects all outbound requests.
- `render.yaml` — Render.com blueprint (web service, Node 20, 1GB disk).
- `.github/workflows/ci.yml` — GitHub Actions CI: runs `npm install` + `test-commands` + `test-all` on push/PR to main/master.

### Changed
- `/vdgirl` now uses `core/http.getBuffer()` (was raw axios) — respects privacy allowlist + DoH fallback.
- `/lyric` now uses LRCLIB (`lrclib.net`) directly for lyrics; fixed provider name `soundcloud` → `scl`.
- `/stk` preview failure is now NON-FATAL — if ffmpeg cannot extract a preview frame from animated WebP, the sticker is still uploaded and sent (warning logged instead of aborting).
- `core/http/dns.js` rewritten cleanly with Vietnamese comments and bootstrap-by-IP strategy.

### Fixed
- `core/http/index.js` `isDnsError()`: bare identifiers `ENOTFOUND`/`ECONNREFUSED`/`ENAMETOOLONG` were unquoted (would throw ReferenceError on DNS failure) — now string literals.
- `catbox.moe`, `lrclib.net`, `cloudflare-dns.com`, `dns.google` added to `DEFAULTS.privacy.allowed_hosts` (in addition to `config.yml`).

### Removed
- `/phatnguoi` (kiểm tra phạt nguội) command — file deleted, all references removed from config, defaults, tests.
