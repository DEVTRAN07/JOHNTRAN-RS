# JOHNTRAN — Bot Zalo bằng Rust

Bot chat cho Zalo. Viết hoàn toàn bằng Rust, không còn code JavaScript.
Người dùng nhắn lệnh trong nhóm Zalo, bot trả lời ngay.

- **64 lệnh**, chia 10 nhóm. Gõ `/menu` trong nhóm để xem đủ.
- **Phiên bản bot: 4.0.0.** Tiền tố lệnh mặc định là `/`.
- **Mục tiêu tốc độ:** mọi lệnh trả lời dưới 1 giây.

## Chạy bot trong 5 phút (máy Mac)

Cần có trước: Rust (cài bằng `rustup`), `ffmpeg`, Xcode Command Line Tools.

```bash
git clone https://github.com/DEVTRAN07/JOHNTRAN-JS.git
cd JOHNTRAN-JS
brew install ffmpeg
cargo build --release -p john-tran
./target/release/john-tran
```

Lần đầu chạy, bot hỏi đăng nhập. Có 2 cách:

1. **Quét mã QR:** bot hiện mã QR ở trang `http://localhost:8000/qr`.
   Mở Zalo trên điện thoại, quét mã là xong.
2. **Dùng cookie đã lưu:** nếu đã có file `account.json` + `cookie.json`,
   bot đăng nhập thẳng, không cần quét lại.

Trang kiểm tra bot còn sống hay không: `http://localhost:8000/health`.

> Chưa thử đăng nhập thật bằng tài khoản Zalo trên máy người dùng.
> Nếu QR không hiện hoặc đăng nhập lỗi, xem mục "Lỗi thường gặp" ở cuối.

## Bot chạy như thế nào

```
Zalo gửi tin nhắn đến → Bot nhận tin → Hiểu lệnh → Chạy lệnh → Gửi trả lời về nhóm
```

1. Bot giữ một đường nối luôn mở tới Zalo để nghe tin nhắn mới.
2. Tin nhắn tới: bot tách tên lệnh (ví dụ `/scl Sơn Tùng`), kiểm tra quyền
   rồi chạy lệnh.
3. Lệnh chạy xong, bot gửi kết quả về đúng nhóm đó.

Quyền có 3 mức: `0` là mọi người, `1` là hỗ trợ bot, `2` là quản trị bot.
Đổi quyền trong `config.toml` (`admin_bot`, `support_bot`).

## 64 lệnh theo nhóm

| Nhóm | Số lệnh | Làm gì |
|---|---|---|
| Info | 2 | `id`, `infofb` — xem ID người/nhóm, thông tin Facebook |
| Utility | 6 | `card`, `getavt`, `getlink`, `getvd`, `getvoice`, `tiktok` — lấy ảnh, link, video |
| Music | 2 | `scl`, `lyric` — tìm nhạc SoundCloud, xem lời bài hát |
| Game | 4 | `caro`, `noitu`, `sam`, `tlmn` — cờ caro, nối từ, sâm lốc, tiến lên |
| Tools | 4 | `autodown`, `autosend`, `stk`, `topchat` — tự tải media, gửi tin định kỳ, ghép khung sticker |
| Anti | 24 | `anti` + 22 công tắc (`antilink`, `antispam`, `antirecall`...) — chặn link, spam, thu hồi tin |
| Group | 3 | `adduser`, `delmsg`, `welcome` — thêm người, xóa tin, chào thành viên mới |
| Admin | 9 | `adc`, `admin`, `reloadconfig`, `restart`, `spam`, `spamsticker`, `theme`, `update`... — chỉ quản trị bot |
| Bot | 6 | `bot`, `command`, `events`, `jobs`, `stats`, `status` — bật/tắt bot, xem trạng thái |
| Special | 4 | `girl`, `hon`, `noi`, `vdgirl` — ảnh, hôn, đọc giọng nói, video |

Tên lệnh có thể có tên ngắn khác (gọi là *alias*). Ví dụ: `uid` là `id`,
`tt` là `tiktok`, `rs` là `restart`, `lrc` là `lyric`.
Đủ 64 lệnh đều có trong code, kiểm chứng ở `crates/commands/src/admin.rs`
(bảng `COMMAND_REGISTRY`).

### Vài lệnh hay dùng

- `/menu` — xem đủ 64 lệnh dạng ảnh.
- `/scl Sơn Tùng` — tìm nhạc, trả số để chọn bài.
- `/theme 1` — đổi ảnh nền cho các thẻ ảnh của bot (có 3 ảnh, gõ
  `1`, `2`, `3`, `random`, `next` hoặc `reset`).
- `/bot on` — bật bot trong nhóm (mặc định nhóm mới là tắt).
- `/anti` — xem các chế độ bảo vệ đang bật/tắt trong nhóm.
- `/update` — bot tự lấy code mới trên GitHub rồi khởi động lại.
  Chỉ quản trị bot dùng được.

## Code nằm ở đâu

Một workspace Cargo duy nhất. Mỗi phần là một crate riêng:

| Thư mục | Làm gì (1 dòng) |
|---|---|
| `apps/john-tran/` | Chương trình chính: đọc cấu hình, đăng nhập, nghe tin nhắn. |
| `apps/john-tran-supervisor/` | Người trông bot: bot tắt thì chạy lại; `/update` thì lấy code mới rồi chạy lại. |
| `crates/zalo/` | Nói chuyện với Zalo: gửi tin, gửi ảnh, xóa tin, kick người. |
| `crates/router/` | Hiểu lệnh: tách tên lệnh, kiểm tra quyền, chống spam. |
| `crates/commands/` | 64 lệnh: mỗi lệnh là một hàm nhỏ. |
| `crates/config/` | Đọc file `config.toml` và biến môi trường. |
| `crates/store/` | Lưu dữ liệu: file JSON trên máy, hoặc Supabase nếu có cấu hình. |
| `crates/cache/` | Nhớ tin nhắn vừa qua (để `/delmsg` và chống thu hồi tìm lại được). |
| `crates/music/` | Tìm và tải nhạc SoundCloud; lời bài hát. |
| `crates/media/` | Tải ảnh/video, ghép khung sticker, cache file media. |
| `crates/canvas/` | Vẽ ảnh: menu, thẻ hồ sơ, bảng trạng thái, bảng nhạc. |
| `crates/anti/` | 22 công tắc bảo vệ nhóm + kiểm tra tin nhắn vi phạm. |
| `crates/games/` | Luật chơi caro, nối từ, sâm lốc, tiến lên. |

Sơ đồ chi tiết xem `docs/ARCHITECTURE.md`.

## Cấu hình

File `config.toml` ở gốc repo. Những mục hay sửa nhất:

```yaml
prefix: "/"                 # ký tự bắt đầu lệnh
name_bot: "ᴶᴼᴴᴺ ᵀᴿᴬᴺ"       # tên bot hiện trong thẻ
admin_bot: ["418669971689260834"]   # ID quản trị bot (lấy bằng /id)
support_bot: ["418669971689260834"] # ID hỗ trợ bot
allow_private_command: false       # false = bot chỉ làm việc trong nhóm
```

Đổi xong chạy `/reloadconfig` trong nhóm (quyền quản trị) là bot nhận
cấu hình mới, không cần khởi động lại.

Biến môi trường ghi đè file (viết hoa, nối bằng `__`). Ví dụ:

```bash
JT_PREFIX="!"                     # đổi tiền tố thành !
OPENAI_API_KEY="sk-..."           # bật AI quét ảnh cho /antinude, /antisex
SUPABASE_URL="https://xxx.supabase.co"
SUPABASE_SERVICE_KEY="..."        # bật lưu dữ liệu lên Supabase
```

File `.env.example` có đủ ví dụ. **Không commit file `.env` thật.**

## Dữ liệu lưu ở đâu

- Mặc định: file JSON `data/store.json` trên máy chạy bot.
- Nếu có `SUPABASE_URL` + `SUPABASE_SERVICE_KEY`: bot lưu lên Supabase
  (5 bảng: `bot_threads`, `bot_users`, `bot_metrics`, `bot_stats`,
  `bot_media_cache`). Cách tạo bảng xem `docs/SUPABASE_SETUP.md`.
- Ảnh nền thẻ: 3 ảnh trong `theme/`. Lựa chọn đang dùng lưu ở
  `theme/selection.json` (mặc định ngẫu nhiên).
- Tin nhắn vừa qua: worker `message-cache` giữ tối đa 50.000 tin trong RAM
  để phục vụ `/delmsg` và chống thu hồi.

## Cập nhật bot

Trong nhóm, quản trị bot gõ `/update`. Bot làm 3 việc:

1. Ghi yêu cầu ra file rồi tự tắt.
2. Supervisor lấy code mới trên GitHub (`git pull`), build lại nếu code đổi.
3. Supervisor chạy lại bot, bot gửi tin báo kết quả về đúng nhóm đã gọi.

Muốn tự cập nhật tay: `git pull` rồi `cargo build --release -p john-tran`
rồi chạy lại. Chi tiết xem `docs/AUTO-UPDATE.md`.

## Panel web

Trang quản lý tĩnh ở `docs/panel.html` (mở bằng trình duyệt).
Panel bản Rust chưa làm xong nên trang này chưa nối được với bot đang chạy.
Khi nào xong sẽ báo sau.

## Lỗi thường gặp

| Hiện tượng | Cách xử lý |
|---|---|
| Quét QR rồi mà bot không vào | Xóa `account.json` + `cookie.json`, chạy lại để quét QR mới. Kiểm tra Zalo trên điện thoại còn đăng nhập không. |
| Bot không trả lời trong nhóm | Nhóm đang tắt bot. Quản trị gõ `/bot on` trong nhóm đó. Bot chỉ làm việc trong nhóm khi `allow_private_command: false`. |
| Lệnh báo "chưa có quyền" | Lệnh đó cần quyền 1 hoặc 2. Thêm ID vào `support_bot` / `admin_bot` trong `config.toml` rồi `/reloadconfig`. |
| `/scl` tìm không ra nhạc | Kiểm tra mạng và `privacy.allowed_hosts` trong `config.toml` có `soundcloud.com` không. |
| Build lỗi `libwebp` trên Mac | Cài Xcode Command Line Tools: `xcode-select --install`. |
| `/theme` báo không tải được ảnh | Kiểm tra mạng tới `thoitietmiennam.edu.vn`. Thiếu ảnh thì bot tự vẽ nền gradient thay thế. |
| Bot tắt sau khi chạy một lúc | Xem log trên màn hình chạy bot. Thoát mã 2 là supervisor sẽ tự chạy lại; thoát mã 3 là đang tự cập nhật. |

## Tài liệu khác

- `docs/ARCHITECTURE.md` — sơ đồ cấu trúc, luồng chạy, cách thêm lệnh mới.
- `docs/ANTI_MODERATION.md` — chi tiết 22 công tắc Anti.
- `docs/SUPABASE_SETUP.md` — nối Supabase.
- `docs/AUTO-UPDATE.md` — tự cập nhật trên Mac/Android.
- `docs/DATA_MODEL.md` — dữ liệu bot lưu những gì, ở đâu.
- `docs/STK-DECORATIONS-API.md` — lệnh `/stk` ghép khung sticker.
- `CHANGELOG.md` — thay đổi theo phiên bản.

## Tham khảo (số liệu kỹ thuật)

- Tổng: **85 file Rust, 58.968 dòng** (đếm bằng `find` + `wc -l` trên
  `apps/` + `crates/`), **481 hàm test** (đếm `#[test]`).
  Lần chạy test đầy đủ gần nhất (2026-11-25): pass toàn bộ, 0 lỗi.
- Workspace: **13 thành viên** (2 app + 11 crate), xem `Cargo.toml` gốc.
- Còn 10 lệnh vẫn chạy bằng chương trình con riêng (spawn binary) thay vì
  chạy thẳng trong code: `tiktok`, `infofb`, `getavt`, `getvd`, `getvoice`,
  `vdgirl`, `girl`, `hon`, `adc`, `getlink`. Đang nối dần sang chạy thẳng.
- Anti đang ở **chế độ quan sát**: trong nhóm đã `/bot on`, bật `/antilink on`
  để ghi log khi tin nhắn khớp quy tắc. Không xóa tin, gửi cảnh cáo hay kick.
  Xem [phạm vi kiểm tra](docs/ANTI_MODERATION.md). Cache tin nhắn và lịch
  tự gửi `autosend` chưa nối vào luồng nghe tin.
- Thư viện Zalo dùng là `zalo-rs` trên GitHub `DEVTRAN07/Zalo-rs`
  (pin `d2ba2818`), gói trong crate `crates/zalo/`.
- Giấy phép: xem `LICENSE`.
