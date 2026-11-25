# 🤖 ᴶᴼᴴᴺ ᵀᴿᴬᴺ

**ᴶᴼᴴᴺ ᵀᴿᴬᴺ** là một chatbot Zalo được phát triển bằng Node.js, dựa trên thư viện [Zalo-Client](https://github.com/DEVTRAN07/Zalo-Client)

> [!NOTE]
> 🦀 **Bản Rust (đang chuyển đổi):** bot đang được viết lại hoàn toàn bằng Rust **ngay trong repo này** — giữ nguyên 64 lệnh, phản hồi và card Canvas như bản JS.
>
> - Code Rust: workspace Cargo tại `crates/` (các crate `jt-*`) + binary `apps/john-tran` (kèm supervisor `apps/john-tran-supervisor`).
> - Sơ đồ kiến trúc + lộ trình chuyển đổi: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md).
> - Chạy thử: `cargo build --release -p john-tran` rồi chạy `target/release/john-tran` (cấu hình xem trong `docs/ARCHITECTURE.md`).
> - Code JavaScript cũ trong repo là bản legacy, sẽ được xóa khi bản Rust biên dịch xanh và chạy được.


> [!IMPORTANT]
> 🚧 **ᴶᴼᴴᴺ ᵀᴿᴬᴺ** hiện đang trong quá trình phát triển.
> 
> Nếu bạn gặp bất kỳ sự cố, lỗi hoặc vấn đề nào trong quá trình sử dụng,  
> hãy **đóng góp** bằng cách báo lỗi hoặc gửi pull request.
>
> 💡 Chúng tôi luôn hoan nghênh mọi sự hỗ trợ từ cộng đồng!

---

## 📚 Tài liệu
📚 Xem tài liệu API tại: [https://github.com/DEVTRAN07/Zalo-Client#readme](https://github.com/DEVTRAN07/Zalo-Client#readme)

📚 Tải liệu Plugins

<details>
<summary>📁 Sự kiện mẫu</summary>

```javascript
module.exports.config = {
    name: "example", // Tên của sự kiện
    event_type: ["message"], // Loại event, có thể nhận nhiều event 1 lúc
    version: "1.0.0", // Phiên bản của sự kiện
    author: "ShinTHL09 ", // Tác giả của sự kiện
    description: "Sự kiện mẫu", // Thông tin sự kiện
    dependencies: {} // Các thư viện cần thiết (Bot sẽ tự cài khi load sự kiện)
};

module.exports.onLoad =  async function({ api, Users, Threads }) {
  console.log("Sự kiện example đã được load");
}

// Bot nhại tin nhắn
module.exports.run = async function({ api, event, eventType, Users, Threads, replyData }) {
    const { threaId, type, data } = event;
    const msg = data.content;
    return api.sendMessage(msg, threaId, type);
};

// Bot nhại tin nhắn có reply
module.exports.run = async function({ api, event, eventType, Users, Threads, replyData }) {
    const { threaId, type, data } = event;
    const msg = data.content;
    return api.sendMessage({ msg, quote: replyData }, threaId, type);
};
```

</details>

<details>
<summary>📁 Lệnh mẫu mẫu</summary>

```javascript
module.exports.config = {
  name: 'example', // Tên của lệnh
  version: '1.0.0', // Phiên bản của lệnh
  role: 0, // Quyền hạn 0: thành viên, 1: support bot, 2: admin bot
  author: 'ShinTHL09', // Tác giả của lệnh
  description: 'Lệnh mẫu', // Thông tin lệnh
  category: 'Tiện ích', // Mục của lệnh
  usage: 'restart', // Cách dùng lệnh
  cooldowns: 2, // Thời gian hồi lệnh
  dependencies: {} // Các thư viện cần thiết (Bot sẽ tự cài khi load lệnh)
};

module.exports.onLoad = async ({ api, Users, Threads }) => {
  console.log("Lệnh example đã được load")
}

module.exports.handleEvent = async ({ api, event, eventType, Users, Threads, replyData }) => {
  console.log("đã có event xảy ra");
}

// lệnh mẫu
module.exports.run = async ({ args, event, api, Users, Thread }) => {
  const { threadId, type } = event;

  return api.sendMessage("Đây là lệnh mẫu", threadId, type);

};

// lệnh mẫu có reply tin nhắn
module.exports.run = async ({ args, event, api, Users, Thread }) => {
  const { threadId, type } = event;

  return api.sendMessage({ msg: "Đây là lệnh mẫu", quote: replyData }, threadId, type);

};
```

</details>

<details>
<summary>📁 Các hàm để xử lí media</summary>

```js
const { processVideo, processAudio } = require("../../utils/index");

processVideo(videoPath, threadId, type); // Xử lí video
processAudio(audioPath, threadId, type); // Xử lí audio

```
</details>


<details>
<summary>📁 Các biến global</summary>

```js
global.client.config // Config bot
global.client.config.prefix // Prefix hiện tại

global.client.commands // Tất cả command
global.client.commands.get("example").config.author // lấy author của lệnh example

global.client.events // Tất cả event
global.client.events.get("example").config.author // lấy author của lệnh example

global.users.admin[0] // ID admin đầu tiên
global.users.support[0] // ID support đầu tiên
```

</details>


<details>
<summary>📁 Các hàm để cập nhật config</summary>

```js
const { updateConfigArray, updateConfigValue, reloadConfig } = require("../../utils/index");

updateConfigArray(key, newArray); // Sửa array trong config
// Example: updateConfigArray("admin_bot", ["1", "2"])

updateConfigValue(key, newValue); // Sửa giá trị trong config
// Example: updateConfigValue("prefix", "!")

reloadConfig();
// Reload lại file config
```
</details>


🗃️ Database (Users & Threads)

<details>
<summary>🧵 Threads</summary>

```js
await Thread.getData("id_box"); // Lấy dữ liệu
await Thread.setData("id_box", data_json); // Lưu dữ liệu
await Thread.getAll(); // Lấy tất cả dữ liệu

// Ví dụ
const databox = (await Thread.getData("id_box")).data;
databox.prefix = "!";
await Thread.setData("id_box", databox);
```
</details>

<details>
<summary>👤 Users</summary>

```js
await Users.getData("user_id"); // Lấy dữ liệu
await Users.setData("user_id", data_json); // Lưu dữ liệu
await Users.getAll(); // Lấy tất cả dữ liệu

// Ví dụ
const datauser = (await Users.getData("user_id")).data;
datauser.money = 1000;
await Users.setData("user_id", datauser);
```
</details>

---

## 🚀 Cài đặt

### 🎵 Lệnh nhạc (`/scl`)

Bot gọi **trực tiếp API của nền tảng** (hoặc endpoint do admin tự cấu hình), không qua proxy trung gian nên không rò rỉ dữ liệu:

| Lệnh | Nguồn | Cần cấu hình? |
|------|-------|---------------|
| `/scl <từ khóa>` | SoundCloud | Không (tự lấy client_id từ asset chính chủ) |

**Cách dùng:**
```
/scl Sơn Tùng MTP      → hiện danh sách 5 bài
/scl 2                 → tải bài số 2 về dạng voice
```
Danh sách kết quả được nhớ 5 phút; trả lời bằng số thứ tự để tải bài.

---

## ⚡ Hiệu năng và chẩn đoán độ trễ

Khi bot phản hồi chậm, hãy chạy lệnh admin `/speed` sau khi bot đã nhận đủ một vài tin nhắn. Báo cáo tách riêng:

- **Nhận tin → phản hồi đầu tiên**: thời gian từ WebSocket event đến khi Zalo xác nhận gửi phản hồi đầu tiên.
- **Handler / pipeline**: thời gian xử lý nội bộ của lệnh.
- **API Zalo và HTTP fetch**: thời gian chờ mạng/API, tách biệt với thời gian handler.
- **Hàng đợi / worker**: số job đang chạy, đang chờ và thời gian chờ trung bình/tối đa.
- **Event loop và tài nguyên media**: độ trễ event loop, số CPU khả dụng, số thread FFmpeg, kích thước worker pool và giới hạn queue STK/tải media.

### Thiết lập cho VPS ít CPU

Mặc định FFmpeg dùng một thread cho mỗi lượt chuyển mã. Trên máy có tối đa 2 CPU, STK/tải media và mỗi worker pool chỉ chạy một tác vụ/worker; global queue cũng chỉ có một job nặng, dành CPU còn lại cho Node.js và listener. Giá trị cũ trong `.env` như `JT_JOB_GLOBAL_CONCURRENCY=4`, `JT_STICKER_CONCURRENCY=4` hay `poolSize: 2` sẽ bị chặn về mức an toàn tự động. Máy nhiều CPU có thể sử dụng thêm tài nguyên theo số lõi khả dụng. Có thể giữ cấu hình an toàn trong `.env`:

```env
JT_FFMPEG_THREADS=1
JT_DOWNLOAD_CONCURRENCY=1
JT_STICKER_CONCURRENCY=1
```

Chỉ nâng lên 2–4 thread hoặc tăng số job sau khi `/speed` cho thấy event loop còn dư tài nguyên. Tăng concurrency trên VPS nhỏ có thể khiến lệnh chữ cũng bị chậm do FFmpeg tranh CPU.

**Lưu ý:** Các benchmark trong CI chỉ đo xử lý nội bộ, không đo mạng Zalo. Nếu P95 `sendMessage` hoặc HTTP Zalo cao, chuyển code sang Rust không thể loại bỏ thời gian máy chủ Zalo hoặc đường truyền; cần kiểm tra kết nối/mạng và số liệu từ chính máy bot.

### Tăng tốc media bằng Rust (tuỳ chọn)

Rust addon được dùng cho **ghép ảnh đại diện + khung PNG tĩnh của /stk**. Tác vụ chạy qua N-API AsyncTask trên worker pool, không chạy tính toán ảnh đồng bộ trên event loop. Máy chưa build addon vẫn dùng Canvas/FFmpeg fallback như trước.

Sau npm ci, trên máy deploy có Rust stable và Cargo:

```bash
npm run build:native
npm start
```

Build tạo native/sticker-rs/sticker_rs.node. CI build addon rồi nạp và kiểm thử trực tiếp trong Node.js (N-API symbols cần tiến trình Node host). Nếu không có file native, bot tự quay về renderer cũ; không cần cài Rust để chạy các lệnh thông thường.

**SCL:** nguồn SoundCloud HLS AAC mặc định được stream-copy sang AAC/ADTS, tránh mã hoá AAC → MP3 → AAC. Khi người dùng chọn chất lượng 128/320, FFmpeg mã hoá AAC trực tiếp đúng một lần.

**STK:** ảnh tĩnh dùng Rust khi addon có mặt; GIF/video vẫn dùng FFmpeg. Các mức thử lại encode được giới hạn còn tối đa 4 profile thay vì 7 profile animation / 5 profile ảnh tĩnh trước đây.

canvas-rs và ffmpeg-rs vẫn được giữ trong repository nhưng chưa được bật trong production build; chỉ mở rộng khi từng addon có kiểm thử tương thích và benchmark riêng. FFmpeg vẫn cần thiết cho video/GIF/audio, và việc dùng Rust không làm giảm thời gian mạng hoặc upload của Zalo.

## 🏗️ Kiến trúc bot — JOHNTRAN V5

> Sơ đồ dưới đây mô tả **kiến trúc xử lý logic V5** và các ranh giới module. Các thư mục cũ vẫn được giữ để tương thích; việc di chuyển toàn bộ mã nguồn sang cấu trúc đích được thực hiện từng bước, không giả định rằng mọi thư mục đích đã tồn tại.

```mermaid
flowchart TB
    Z["Zalo Client / WebSocket"] --> GW["Gateway<br/>Nhận sự kiện · chuẩn hoá payload"]
    GW --> CORE["Core Pipeline<br/>Parse · chống spam · quyền · cooldown"]
    CORE --> RESP["Response Controller<br/>ACK · tiến trình · kết quả"]
    CORE --> DISPATCH["Command Dispatcher<br/>Registry · alias · plugin"]
    DISPATCH --> FAST["Fast Path<br/>Lệnh nhẹ, phản hồi trực tiếp"]
    DISPATCH --> TASK["Task Manager<br/>Timeout · dedupe · cancellation"]
    TASK --> Q["Queue Router<br/>Backpressure · priority"]
    Q --> MQ["Music Lane"]
    Q --> VQ["Media Lane"]
    Q --> CQ["Canvas Lane"]
    MQ --> MW["Music Engine / Workers"]
    VQ --> VW["Media Engine / Workers"]
    CQ --> CW["Canvas Engine / Workers"]
    MW --> ZA["Zalo Adapter"]
    VW --> ZA
    CW --> ZA
    CORE --> SVC["Shared Services"]
    TASK --> SVC
    MW --> SVC
    VW --> SVC
    CW --> SVC
    SVC --> STORE["Storage / Repositories"]
    SVC --> CACHE["Cache"]
    SVC --> OBS["Metrics · Logs · Health"]
    ZA --> Z
```

### Luồng xử lý một tin nhắn

1. **Gateway** nhận event từ Zalo và chuẩn hoá dữ liệu đúng một lần.
2. **Core Pipeline** xác định lệnh, kiểm tra quyền, cooldown, chống spam và trạng thái lệnh.
3. **Dispatcher** chọn fast path cho lệnh nhẹ hoặc chuyển tác vụ nặng sang Task Manager.
4. **Queue Router** đưa tác vụ vào lane riêng (music, media, canvas), giới hạn concurrency và hàng đợi.
5. **Engine/Worker** xử lý tác vụ; thao tác cần phiên đăng nhập Zalo đi qua Zalo Adapter.
6. **Response Controller** gửi ACK/progress/kết quả; Metrics ghi nhận thời gian dispatch, queue, xử lý và gửi phản hồi.

### Bản đồ module hiện có → trách nhiệm V5

| Module hiện tại | Trách nhiệm trong kiến trúc V5 |
|---|---|
| `core/login.js`, `core/listen.js` | Gateway và vòng đời Zalo client |
| `core/handle/*` | Core pipeline và command dispatch |
| `core/loader/*`, `plugins/commands/*`, `plugins/events/*` | Plugin discovery, registry và command handlers |
| `core/jobQueue.js`, `core/workerPool.js`, `core/workers/*` | Queue router và worker execution |
| `core/music/*` | Music engine |
| `core/stickerFrames.js`, `core/stickerService.js` | Khung Discord trong suốt, ghép ảnh/GIF/video và gửi sticker Zalo |\n| `core/stickerStore.js` | Kho sticker hiệu ứng có sẵn, dùng riêng cho `/spamsticker` |
| `core/mediaDownloader.js`, `mediaCache.js`, `mediaReply.js`, `videoMeta.js`, `tiktok.js` | Media engine |
| `core/canvas/*` | Canvas renderer |
| `core/storage/*`, `core/controller/*`, `utils/db.js` | Storage và repositories |
| `core/cache.js`, `core/cache/*`, `core/http/*` | Cache và HTTP services |
| `core/metrics.js`, `core/monitoring.js`, `core/health.js` | Observability và health |
| `panel/*` | Quản trị bot/panel, tách khỏi luồng xử lý message |

### Cấu trúc đích khi hoàn tất migration

```text
JOHNTRAN-JS/
├── core/
│   ├── gateway/          # Zalo client, listener, event normalization
│   ├── handle/           # Core pipeline, validation, dispatcher
│   ├── commands/         # Registry, aliases, command context
│   ├── engines/
│   │   ├── music/
│   │   ├── sticker/
│   │   ├── media/
│   │   ├── canvas/
│   │   ├── group/
│   │   ├── user/
│   │   └── ai/
│   ├── processing/
│   │   ├── queue/
│   │   ├── workers/
│   │   ├── taskManager.js
│   │   └── scheduler.js
│   ├── services/         # Zalo adapter, provider clients, storage
│   ├── data/             # Controllers và repositories
│   ├── infrastructure/  # Config, cache, logger, metrics, security
│   └── utils/
├── plugins/
│   ├── commands/         # Giữ nguyên tên lệnh và contract cũ
│   └── events/
├── panel/
├── assets/
├── data/
├── temp/
├── scripts/
└── test/
```

**Nguyên tắc migration:** giữ nguyên tên lệnh, alias, quyền, config và plugin contract; không di chuyển/xoá hàng loạt file trong một lần. Mỗi module chỉ được chuyển sau khi có facade tương thích và regression tests. Các lane queue phải có giới hạn pending/concurrency, timeout và xử lý lỗi độc lập để tác vụ media chậm không chặn lệnh nhẹ.

**Trạng thái:** queue/worker là lát cắt V5 đã có trong codebase; sơ đồ cấu trúc đích là kế hoạch migration. Không coi các thư mục trong “Cấu trúc đích” là đã được tạo đầy đủ.

**Tính năng nổi bật v3:**
- **Photo Theme đồng bộ**: thư mục `theme/` lưu ba ảnh nền được chọn bằng `/theme 1`, `/theme 2`, `/theme 3`; `/theme random` xoay ngẫu nhiên và `/theme next` chuyển ảnh. Nếu thiếu file, renderer tự tải ảnh từ `theme/sources.json` và cache vào thư mục này. Mọi Canvas dùng chung ảnh nền full-bleed, lớp phủ navy trong suốt, Aurora ribbons, starfield và panel kính neon cyan; bảng màu nhận diện cyan được giữ cố định.
- **Cỡ ảnh chỉnh được 1 chỗ**: `config.yml → canvas.width` (mặc định **750** = Zalo gửi **NGUYÊN BẢN**, ảnh nét, không bị nén/resize thành HD). Đổi sang `1280` nếu muốn ảnh lớn hơn (nhưng Zalo sẽ resize + nén). Cũng đổi được bằng biến môi trường `JT_CANVAS__WIDTH`.
- **Render chất lượng cao nhất**: `antialias/quality = "best"`, lưu PNG lossless → chữ sắc, ảnh nền không rỗ. Bố cục tự co theo cỡ (750px → menu 2 cột, nhạc 2 cột; ≥1100px → 3/4 cột như cũ).
- **PNG lossless**: ảnh lưu PNG không nén (`canvas.quality` trong config) — giữ original.
- **8 family font** để ảnh đa dạng: `JT` (sans), `JT-Display` (serif, tiêu đề), `JT-Round` (bo tròn), `JT-Mono` (số liệu/thời gian) — kèm bản Bold; tự động đăng ký theo hệ điều hành (macOS/Windows/Linux).
- **Mọi lệnh đều thả icon**: 👍 khi bắt đầu xử lý → ✅ khi xong / 😢 khi lỗi (lệnh tự thả reaction — nhạc, autodown — thì bot không thả thêm).
- **Menu phân trang thật sự**: `/menu next` / `/menu prev` / `/menu <số>` / `/menu out`; khi menu đang mở thì gõ trần `next` / `prev` / `out` (khỏi prefix) cũng chuyển trang được — không bị cooldown chặn. Nhạc (`/scl next`) cũng vậy.
- **Tự thu hồi tin bot**: tin nhắn, ảnh/tệp, voice, video, sticker và thẻ liên hệ do bot gửi được thu hồi bằng API `undo` sau 1 phút. Đây không phải TTL gốc của Zalo nên không có đồng hồ đếm hay hiệu ứng nứt; lịch thu hồi trong RAM sẽ mất nếu bot khởi động lại trước hạn.
- **Đổi storage**: bỏ better-sqlite3 (native), dùng JSON store atomic ghi `data/store.json`, mỗi bot con một file riêng.
- **Web panel + bot con**: bật `panel.enabled: true` rồi chạy `npm start`, mở `http://localhost:3000` — tạo/dừng/xoá bot con, log realtime, QR đăng nhập, metrics bar, auto-restart, watchdog crash loop. Khi bind `0.0.0.0` hoặc triển khai cloud, bắt buộc đặt `JT_PANEL__TOKEN` (ít nhất 32 ký tự; khuyến nghị `openssl rand -hex 32`). Dashboard gửi token bằng `Authorization: Bearer`, không dùng query string. CORS ngoài origin phải khai báo trong `panel.allowed_origins` hoặc `JT_PANEL__ALLOWED_ORIGINS`.
- **Đã xoá toàn bộ lệnh game** (taixiu, baucua, daily, tiền tệ, dt/dautruong...) và dữ liệu liên quan.

**Nguyên tắc bảo mật:**
- `privacy.allowed_hosts`: chỉ các host được liệt kê mới được phép gửi request (kiểm tra ở cả `core/http` và interceptor axios toàn cục).
- Endpoint dịch vụ ngoài (autodown, tải media...) **không hardcode** — admin đặt trong `config.yml → services`, để trống là tắt hoàn toàn.
- Secret (token, key, cookie, URL ký...) tự động che `***` trong log.
- Config đóng băng sau khi nạp; không thể bị sửa lúc chạy.

**Lệnh nhạc VIP:**
| Lệnh | Chức năng |
|---|---|
| `/scl <từ khóa>` | Tìm nhạc SoundCloud → trả lời số → tải voice; thêm `320` hoặc `-q 320` để lấy chất lượng cao |
| `/lyric <từ khóa>` | Lời bài hát (thẻ AI) — không nhập = bài tìm gần nhất |

**Lệnh tiện ích:**
| Lệnh | Chức năng |
|---|---|
| `/getavt` | Lấy avatar theo mẫu Kenne400k: `/getavt id <uid>` • `link <link>` • `user [@tag]` |
| `/card [uid \| @tag]` | Thẻ hồ sơ Zalo layout Kenne400k: nền ảnh + **avatar tròn** + cột thông tin bên phải (cyan `#00FFFF`, link xanh lá `#00FF33`) |
| `/tiktok <username>` | Thẻ thông tin TikTok (followers, thích, video, xác minh) |
| `/tiktok video <link>` / `tiktok music <link>` | Tải video/nhạc TikTok |
| `/infofb <username \| uid \| link>` | Thẻ thông tin Facebook (không cần token) |
| `/cardzalo [uid \| @tag]` | Thẻ hồ sơ người dùng Zalo (ảnh canvas) |
| `/getlink` (reply tin) | Lấy link media từ tin nhắn được reply |
| `/getvoice` (reply video) | Trích xuất audio từ video rồi gửi voice |
| `/getvd` (reply video) | Tải video gốc → upload asyncfile → gửi video gốc (không nén) |
| `/stk` (reply ảnh/GIF/video hoặc link) | Tạo sticker mới với 5 khung phong cách Discord, vùng giữa trong suốt |\n| `/delmsg <N>` / `/delmsg <N> @tag` | Admin bot hoặc admin nhóm xóa tối đa N tin gần nhất trong cache 24 giờ của chính mình (không tag) hoặc người được tag; chỉ gồm tin bot đã nhận khi đang chạy (Zalo không còn API tải lịch sử nhóm), tối đa 100 tin/lần; tài khoản bot cần quyền xóa tin trong nhóm |
| `/autodown on` / `off` / `status` | Bật tự tải media trong nhóm. Đang bật thì **mọi link gửi vào nhóm** đều được tự tải (không cần prefix). Bot bỏ qua tin do chính mình gửi và tin là lệnh → không bị lặp |
| `/noi <văn bản>` | Bot đọc thành giọng nói (cần `ai.tts_enabled: true`) |
| `/events [tên] on\|off` | Bật/tắt **bộ sự kiện tự động** (mặc định tắt) |
| `/stats` | Thẻ thống kê ngày (lệnh, nhạc, lỗi, top lệnh, cache hit rate) |

**STK — tạo sticker với khung Discord:**
- `/stk` — reply ảnh/GIF/video để tạo sticker với khung Discord Classic.
- `/stk 1` đến `/stk 5` — chọn mẫu khung; `/stk random` — chọn ngẫu nhiên; `/stk khung` — xem danh sách mẫu.
- `/stk <link media> [1-5]` — tạo sticker từ link.
- Khung có nền trong suốt và được ghép lên từng frame; bot nén file theo giới hạn 512 KB trước khi upload.

**Điều hướng menu & nhạc (không cần nhớ lệnh dài):**
- Menu chỉ có `/menu` (bỏ alias `/menu2` vì gõ `/menu2` bị hiểu là mở lại trang 1, gây nhầm) — muốn tới trang 2 thì gõ `/menu 2`.
- Menu: `/menu` → trang 1, `/menu next` / `/menu prev`, `/menu <số>`, `/menu out` (đóng). Bố cục 3 cột × 3 hàng = 9 lệnh/trang.
- Khi menu đang mở, gõ trần **`next`** / **`prev`** / **`out`** (không cần prefix) cũng chuyển trang được.
- Nhạc: `/scl <từ khóa>` → `/scl next` / `/scl prev` / `/scl out`, hoặc gõ trần **`next`** / số thứ tự khi đang có kết quả. Kết quả hiện dạng lưới 4 cột (8 bài/trăng), xếp bài nhiều người nghe & thích nhất lên đầu.
- Kết quả nhạc **xếp bài nhiều người nghe & thích nhất lên đầu** (20 bài/trang, mỗi trang 8 bài).

**Bộ sự kiện tự động** — **mặc định TẮT**, phải bật bằng lệnh `/events <tên> on`:
| Lệnh bật | Sự kiện |
|---|---|
| `/events welcome on` | 👋 Có thành viên mới → thẻ chào mừng + mention + reaction |
| `/events bye on` | 🚪 Có thành viên rời/bị kick → thẻ tạm biệt |
| `/events rank on` | 🏆 Chat để nhận EXP (30s/lần), lên level → thẻ chúc mừng |
| `/events react on` | 😍 Thả icon/emoji cho **mọi tin nhắn** của thành viên (10s/người, bỏ qua lệnh) |
| `/events guard on` | 🚨 Canh link lạ, link mời nhóm Zalo và từ cấm (`assets/spam/badwords.txt`): 3 lần cảnh cáo, vi phạm lần thứ 4 → kick |
| `/events` | Xem trạng thái tất cả + hướng dẫn bật/tắt |
| `/events guard allow <host>` / `guard allowed` | Thêm / xem host được phép (mặc định: youtube, facebook, tiktok, instagram...) |

**Chính sách Anti:** Anti-Link, Anti-Spam, chống dội bom sticker, Guard và AutoKick lưu số lần vi phạm theo từng thành viên trong từng nhóm. Ba lần đầu chỉ cảnh cáo; lần vi phạm thứ tư mới thử kick. Nếu Zalo từ chối kick, bộ đếm giữ ở 3 để thử lại khi tái phạm. Bot thu hồi tin tự kiểm thử của chính mình nhưng không tự cảnh cáo/kick tài khoản bot.

**Lệnh spam (chỉ admin bot):**
| Lệnh | Chức năng |
|---|---|
**Autodown — tự tải link trong nhóm (sau `/autodown on`):**
- Nhận **mọi dạng Zalo gửi link**: gõ tay, link kèm chú thích, tin chia sẻ (`href`/`url`/`link`), link gợi ý, object lồng object — bot tự quét tìm URL.
- Tải media (pure JS, không dùng yt-dlp/Python): TikTok qua `services.tiktok_api_url` (tikwm + dự phòng). YouTube/Facebook/Instagram/Twitter và các trang khác tự trích xuất link trực tiếp từ thẻ meta (og:video/twitter:player) của trang; nếu thất bại thì dùng endpoint `services.media_downloader_url` trong config.yml (nếu admin cấu hình). Nếu không có endpoint và trích xuất meta thất bại, link đó sẽ báo lỗi tải.
- Video → gửi video; chỉ có tiếng → tải mp3 gửi voice.
- **Chất lượng**: tuỳ theo nguồn endpoint trả về (giới hạn file Zalo mặc định 200MB, đổi bằng biến `JT_MAX_VIDEO_MB`).
- TikTok/Douyin: thử API công khai (chain: `services.tiktok_api_url` → tikwm → dự phòng). Các API public hiện hay chết nên **nên tự cấu hình `services.tiktok_api_url`** nếu có nguồn riêng.
- Nền tảng không hỗ trợ (link lạ) → bot im lặng, không làm nhiễu nhóm.

**Lệnh spam (chỉ admin bot):**
| Lệnh | Chức năng |
|---|---|
| `/spam @bạn` | Spam tin nhắn + tag người kia, nội dung **ngẫu nhiên mọi ngôn ngữ trong `assets/spam/*.txt`** |
| `/spam @bạn -t 50 -d 1` | 50 lần, mỗi 1 giây (`-t 0` = không giới hạn) |
| `/spam @bạn Xin chào` | Dùng câu tự gõ thay vì câu trong folder |
| `/spam @bạn en` | Chỉ dùng câu tiếng Anh (`vi\|en\|zh\|ja\|ko\|th\|mix`) |
| `/spam list` / `reload` | Xem ngôn ngữ & số câu / nạp lại sau khi sửa file |
| `/spam off` | Dừng job spam đang chạy trong nhóm |
| `/spamsticker on [số lần]` | Spam sticker **hiệu ứng màn hình** (gây lag) — nguồn `stickers.zaloapp.com`, bot tự lọc sticker `effectId > 0` |
| `/spamsticker off` | Dừng spam sticker |
| `/spamsticker list` / `reload` / `test` | Xem kho / nạy lại / kiểm tra nguồn (không spam) |


- Folder ngôn từ spam: `assets/spam/*.txt` — MỖI FILE = MỘT NGÔN NGỮ (`vi`, `en`, `zh`, `ja`, `ko`, `th`, `mix`). Mỗi dòng một câu, dòng `#` là chú thích. Sửa file xong gõ `/spam reload`, **không cần sửa code**.
- Kho sticker hiệu ứng nạp 1 lần rồi nhớ 30 phút; mỗi lần `reload` xáo trộn và quét 24 bộ sticker mới.
- `core/stickerStore.js`: catalog từ `stickers.zaloapp.com/sticker` → `getStickerCategoryDetail` → giữ sticker `effectId > 0`.

**Kiến trúc + vận hành:**
- `/stats` — thẻ thống kê ngày (lệnh, nhạc, lỗi, top lệnh, cache hit rate).
- **Hot-reload**: sửa file plugin là tự nạp lại (`hot_reload: true`).
- **LRU cache** cho group/user info + kết quả nhạc (ít gọi API Zalo hơn).
- **Audit log**: mọi hành động admin ghi vào `data/audit.log`, xem qua panel `/api/metrics`.
- Test harness: `node scripts/test-commands.js` (cấu hình + chạy pipeline mọi lệnh) và `node scripts/test-all.js` (kiểm tra chi tiết từng chức năng).

---

## 🖥️ Tự triển khai bot 24/7 (VPS, không cần Docker)

### Chuẩn bị

- VPS Ubuntu 22.04/24.04 hoặc máy chủ riêng có kết nối Internet ổn định.
- Node.js **22** (tối thiểu 20.18) và npm.
- Rust toolchain là tùy chọn; chỉ cần khi muốn build Rust message-cache sidecar thay cho Node Worker fallback.
- Giữ thư mục `data/`, `logs/`, tài khoản/cookie và cấu hình ở nơi có lưu trữ bền vững.

### Cài đặt và chạy trên VPS

```bash
git clone https://github.com/DEVTRAN07/JOHNTRAN-JS.git
cd JOHNTRAN-JS
npm ci
cp .env.example .env
```

**Message-cache:** khi chạy trực tiếp trên VPS, bot tự dùng Node Worker nếu không có Rust sidecar; không cần cài Rust để chạy. Muốn bật Rust sidecar tùy chọn, cài Rust/Cargo rồi chạy `npm run build:message-cache` một lần sau `npm ci`.

Điền thông tin Zalo, admin và Panel token vào `.env`; mặc định không cần Supabase. Cấu hình `config.yml`, sau đó chạy:

```bash
npm start
```

Dùng PM2 hoặc systemd để tự khởi động lại tiến trình sau reboot. Không xóa `data/` và `logs/` khi cập nhật bot. Nếu bật Panel công khai, đặt token mạnh và giới hạn origin truy cập.

### Lưu dữ liệu

- Mặc định bot dùng **JSON local** tại `data/store.json`; không gọi database từ xa trong luồng xử lý tin nhắn.
- File này giữ cấu hình nhóm, người dùng, thống kê và dữ liệu tính năng. Sao lưu thư mục `data/` định kỳ.
- Với máy chủ dùng ổ đĩa tạm, đặt `JT_PERSISTENT_DIR` tới thư mục volume bền vững.
- Supabase chỉ được sử dụng khi chủ động đặt cả `JT_DB_DRIVER=supabase` và `JT_ENABLE_REMOTE_DATABASE=true`, cùng credentials hợp lệ. Chỉ thêm cấu hình này khi thực sự cần đồng bộ nhiều tiến trình/máy.
- Có thể publish giao diện Panel tĩnh từ thư mục `docs/` bằng GitHub Pages.
- REMOTE PANEL URL phải trỏ đến domain/IP của máy chủ bạn tự quản lý; token là `JT_PANEL__TOKEN`.
- Mở cổng cần thiết trên firewall và cấu hình HTTPS/reverse proxy trước khi public Panel.

## 🔧 Yêu cầu

- **Node.js** phiên bản **v20.18 trở lên** (khuyến nghị Node.js 22)

- **Khi sử dụng hệ điều hành Windowns bạn cần phải cài các font trong plugins/cache/... để có font chữ cho canvas**

### 📦 Cài đặt Bot

```bash
git clone https://github.com/DEVTRAN07/JOHNTRAN-JS.git
cd JOHNTRAN-JS
npm install
```

> **Lưu ý `zalo-client`:** thư viện chưa publish lên npm. Bot đang gắn bản build sẵn qua `file:../Zalo-Client` (clone + `npm run build` repo [Zalo-Client](https://github.com/DEVTRAN07/Zalo-Client) cạnh thư mục bot). Khi đã publish npm, đổi thành `"zalo-client": "^3.0.0"` trong package.json.

---

### 🔐 Panel & triển khai an toàn (v4)

- Panel mặc định tắt. Khi mở public/cloud, đặt `JT_PANEL__TOKEN` bằng secret mới sinh (không dùng token từng commit trong repo). Ví dụ: `openssl rand -hex 32`.
- Có thể cấu hình bằng biến môi trường: `JT_PANEL__ENABLED=true`, `JT_PANEL__HOST=0.0.0.0`, `JT_PANEL__PORT=3000`, `JT_PANEL__TOKEN=<secret>`.
- Chỉ chạy local có thể đặt `JT_PANEL__HOST=127.0.0.1`; ở chế độ loopback token không bắt buộc.
- Bridge bot nội bộ dùng secret độc lập `JT_BRIDGE_TOKEN` (để trống sẽ tự sinh khi Panel khởi động), không tái sử dụng token dashboard.
- Dashboard gửi token qua header `Authorization: Bearer <token>`; token chỉ lưu trong `sessionStorage` của tab và không được gắn vào URL. Token qua query string bị từ chối.
- `/api/*`, `/metrics` và endpoint QR đều cần xác thực. `/health` và các file giao diện tĩnh vẫn public cho health-check và tải giao diện.
- Dashboard chạy ở domain khác phải được thêm vào `panel.allowed_origins` hoặc `JT_PANEL__ALLOWED_ORIGINS` (các origin phân tách bằng dấu phẩy). Không bật wildcard CORS.
- Nếu trước đây dùng token đã commit trong lịch sử Git, hãy coi token cũ đã lộ và thay mới ở mọi nơi đang triển khai.

## 🔐 Đăng nhập Bot

### ✅ Cách 1: Đăng nhập bằng **QR Code**

1. Chạy bot bằng lệnh:
   ```bash
   npm start
   ```
2. Mở file `qr.png` được tạo trong thư mục bot và quét mã bằng ứng dụng Zalo
3. Sau khi đăng nhập thành công, bot sẽ tự động lưu **cookie** cho những lần đăng nhập tiếp theo

📘 Xem tài liệu chi tiết tại:  
👉 [https://github.com/DEVTRAN07/Zalo-Client#qr-login](https://github.com/DEVTRAN07/Zalo-Client#qr-login)

### ✅ Cách 2: Đăng nhập bằng **Cookie**

1. Tạo file `account.json` với nội dung:

   ```json
   {
     "imei": "Imei_Cua_Ban",
     "userAgent": "userAgent_Cua_Ban",
     "cookie": "cookie.json"
   }
   ```

2. Thay thế các giá trị `imei`, `userAgent`

3. Tạo file `cookie.json` và dán nội dung cookie Zalo vào
4. Chạy bot bằng lệnh:
   ```bash
   npm start
   ```

📘 Có thể dùng công cụ ZaloDataExtractor để lấy `imei` `userAgent` `cookie`:
👉 [https://github.com/JustKemForFun/ZaloDataExtractor/](https://github.com/JustKemForFun/ZaloDataExtractor/)

📘 Xem hướng dẫn chi tiết cách lấy cookie tại:  
👉 [https://github.com/DEVTRAN07/Zalo-Client#cookie-login](https://github.com/DEVTRAN07/Zalo-Client#cookie-login)

---

## 📄 Giấy phép

Phát hành theo giấy phép **MIT License**

---



## STK Discord Decorations API

The `/stk` command can browse the cached Discord avatar decoration catalog, search by keyword, apply a decoration by ID, or choose a random decoration. API documentation: [docs/STK-DECORATIONS-API.md](docs/STK-DECORATIONS-API.md).
