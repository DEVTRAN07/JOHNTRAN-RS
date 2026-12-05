# JOHNTRAN — Bot Zalo bằng Rust

Bot chat Zalo; runtime, listener, router và command handlers chạy bằng Rust, không cần Node.js.
Người dùng nhắn lệnh trong nhóm Zalo; listener dùng hàng đợi có giới hạn và ACK sớm cho lệnh còn xử lý.

- **78 lệnh** được đăng ký trong `COMMAND_REGISTRY`; gõ `/menu` trong nhóm để xem.
- **Phiên bản bot: 1.0.0.** Tiền tố lệnh mặc định là `/`.
- **Mục tiêu tốc độ:** lệnh nhẹ hướng đến phản hồi đầu tiên dưới 1 giây. Lệnh tải media, gọi AI hoặc chờ Zalo có thể mất lâu hơn; bot gửi ACK sớm khi handler chưa hoàn tất.

## Chạy bot trong 5 phút (máy Mac)

Cần có trước: Rust (cài bằng `rustup`), `ffmpeg`, Xcode Command Line Tools.

```bash
git clone https://github.com/DEVTRAN07/JOHNTRAN-RS.git
cd JOHNTRAN-RS
brew install ffmpeg
cargo build --release -p john-tran -p john-tran-supervisor -p cache
../johntran-target/release/john-tran
```

Build ra ngoài repo: cargo đặt binary ở `../johntran-target/` (theo
`.cargo/config.toml`) nên thư mục repo không phình to vì `target/`.
Chạy bằng supervisor: `../johntran-target/release/john-tran-supervisor -- ~/JOHNTRAN-RS`.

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

## 77 lệnh theo nhóm

| Nhóm trong registry | Số lệnh | Lệnh |
|---|---:|---|
| Hệ thống | 16 | `adc`, `admin`, `bot`, `events`, `jobs`, `add`, `prefix`, `reloadconfig`, `restart`, `setprefix`, `spam`, `spamsticker`, `stats`, `style`, `theme`, `update` |
| Nhóm | 3 | `adduser`, `autokick`, `delmsg` |
| Tiện ích | 16 | `afk`, `autodown`, `autosend`, `card`, `get`, `getavt`, `getlink`, `getvd`, `getvoice`, `id`, `infofb`, `menu`, `mybank`, `stk`, `tiktok`, `topchat` |
| Anti | 23 | `anti` + 22 công tắc (`antilink`, `antispam`, `antirecall`...) |
| AI | 2 | `ask`, `noi` |
| Game | 6 | `caro`, `ghepchu`, `noitu`, `sam`, `tlmn`, `tt` |
| MyBot | 2 | `command`, `status` |
| Giải trí | 5 | `gif`, `girl`, `meme`, `pin`, `vdgirl` |
| Hành động | 1 | `hon` |
| Nhạc | 2 | `lyric`, `scl` |
| Quản lý nhóm | 1 | `welcome` |

Tên lệnh có thể có tên ngắn khác (gọi là *alias*). Ví dụ: `uid` là `id`,
`tik` là `tiktok`, `rs` là `restart`, `lrc` là `lyric`.
Danh sách trên được lấy từ 74 mục trong `crates/commands/src/admin.rs`
(bảng `COMMAND_REGISTRY`), là nguồn metadata dùng cho menu và /cmd.

### Vài lệnh hay dùng

- `/menu` — xem đủ 75 lệnh dạng ảnh.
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
| `crates/commands/` | 78 lệnh đã đăng ký; logic được dispatch qua các handler Rust. |
| `crates/config/` | Đọc file `config.toml` và biến môi trường. |
| `crates/store/` | Lưu dữ liệu: file JSON trên máy, hoặc Supabase nếu có cấu hình. |
| `crates/cache/` | Nhớ tin nhắn vừa qua (để `/delmsg` và chống thu hồi tìm lại được). |
| `crates/music/` | Tìm và tải nhạc SoundCloud; lời bài hát. |
| `crates/media/` | Tải ảnh/video, ghép khung sticker, cache file media. |
| `crates/canvas/` | Vẽ ảnh: menu, thẻ hồ sơ, bảng trạng thái, bảng nhạc. |
| `crates/panel/` | HTTP panel, API trạng thái và quản lý bot. |
| `crates/anti/` | 22 công tắc bảo vệ nhóm + pipeline kiểm tra sự kiện vi phạm. |
| `crates/games/` | Luật chơi caro, nối từ, sâm lốc, tiến lên. |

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
PREFIX="!"                     # đổi tiền tố thành !
OPENAI_API_KEY="sk-..."           # bật AI quét ảnh cho /antinude, /antisex
SUPABASE_URL="https://xxx.supabase.co"
SUPABASE_SERVICE_KEY="..."        # bật lưu dữ liệu lên Supabase
```

File `.env.example` có đủ ví dụ. **Không commit file `.env` thật.**

## Dữ liệu lưu ở đâu

- Mặc định: file JSON `data/store.json` trên máy chạy bot.
- Nếu có `SUPABASE_URL` + `SUPABASE_SERVICE_KEY`: bot lưu lên Supabase
  (5 bảng: `bot_threads`, `bot_users`, `bot_metrics`, `bot_stats`,
  `bot_media_cache`).
- Ảnh nền thẻ: 3 ảnh trong `theme/`. Lựa chọn đang dùng lưu ở
  `theme/selection.json` (mặc định ngẫu nhiên).
- Tin nhắn vừa qua: worker `message-cache` giữ tối đa 50.000 tin trong RAM
  để phục vụ `/delmsg` và chống thu hồi.

## Cập nhật bot

Lệnh `/update` chỉ hoạt động khi bot được khởi chạy dưới
`john-tran-supervisor`. Khi có yêu cầu, bot ghi `data/update-request.json`
rồi thoát mã 3; supervisor lấy code mới từ GitHub `main`, build lại khi
cần, khởi động bot và gửi báo cáo về nhóm đã gọi.

Nếu chạy trực tiếp binary `john-tran` mà không có supervisor, `/update`
sẽ trả hướng dẫn chạy dưới supervisor, không tự ý `git pull`.

Muốn cập nhật tay: `git pull`, sau đó
`cargo build --release -p john-tran -p john-tran-supervisor -p cache`
rồi khởi động lại bot.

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

- `CHANGELOG.md` — thay đổi theo phiên bản.

## Trạng thái kỹ thuật

- `Cargo.toml` khai báo **14 workspace members**: 2 ứng dụng và 12 crate.
- Registry hiện có **78 lệnh**. Mười lệnh từng được chạy bằng binary riêng
  (`tiktok`, `infofb`, `getavt`, `getvd`, `getvoice`, `vdgirl`,
  `girl`, `hon`, `adc`, `getlink`) đều đã được nối trực tiếp vào
  handler Rust. Router không còn bộ dispatch spawn binary cho từng lệnh;
  các binary tiện ích cũ vẫn được giữ làm target độc lập.
- Listener giới hạn tối đa 64 handler lệnh cùng lúc; queue lệnh mỗi nhóm
  tối đa 128 job, queue tin thường/game tối đa 64 job. Nếu handler chưa xong
  sau khoảng 250 ms, listener thử gửi ACK trung gian (timeout gửi ACK 500 ms).
  Đây là cơ chế phản hồi sớm, không phải cam kết mọi tác vụ tải media/AI hoặc
  mọi lần gửi qua Zalo hoàn tất dưới 1 giây.
- `autosend` đã được nối vào ticker 60 giây và quét các nhóm được bật.
  `/jobs` tách số chờ của queue lệnh có prefix và queue plain/game; đồng
  thời hiển thị handler slots, số worker nhóm và cache tin nhắn. Chưa có
  nhãn/timing từng job, thống kê wait/run, retry/failure hoặc media-cache
  hit/file counts.
- Anti event đã đi qua `anti::plan_anti_event`; tùy cờ nhóm, pipeline có thể
  tiếp tục kiểm tra URL, AI hoặc QR. Hành động thực tế còn phụ thuộc cấu hình,
  quyền bot trong nhóm và phản hồi API Zalo.
- Các bước kiểm tra CI được khai báo tại `.github/workflows/ci.yml`.
- Thư viện Zalo dùng là `zalo-rs` trên GitHub `DEVTRAN07/Zalo-rs`
  (pin `d2ba2818`), gói trong crate `crates/zalo/`.
- Giấy phép: xem `LICENSE`.
