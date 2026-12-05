# jt-api — service API riêng của JOHNTRAN-RS

Service chạy **1 cổng riêng (mặc định 8001)** trên **máy chủ** (máy Mac của
user, nơi chạy bot chính). Mọi máy bot khác chỉ cần trỏ `base_url` về nó,
**không cài gì thêm** trên từng máy bot: không Ollama, không `say`, không
từ điển, không dataset lời.

> Panel bot là 8000, bridge là 4317 — jt-api dùng 8001, không trùng.

## Chạy ở đâu

- **Máy chủ**: máy Mac của user (máy đang chạy bot + có `say` + cài Ollama).
  Chạy cùng máy với bot chính là cách đơn giản nhất: `JT_API_OLLAMA_URL`
  mặc định `http://localhost:11434` là Ollama trên chính máy đó.
- **Máy bot khác**: không chạy jt-api, chỉ trỏ env về máy chủ (xem dưới).
- Muốn public qua mạng: dùng Tailscale Funnel như panel bot
  (`tailscale funnel 8001`), hoặc mở port trên máy chủ. Không khuyến nghị
  mở thẳng 8001 ra internet nếu chưa đặt `JT_API_KEY`.

## Chạy service

```bash
# trong repo JOHNTRAN-RS (đã có sẵn binary sau khi build)
JT_API_PORT=8001 JT_API_KEY=<key-chung> cargo run -p jt-api --release
# hoặc chạy binary trực tiếp:
# ./target/release/jt-api
```

## Env của service (đặt trên MÁY CHỦ)

| Env | Mặc định | Nghĩa |
| --- | --- | --- |
| `JT_API_PORT` | `8001` | Cổng service |
| `JT_API_HOST` | `0.0.0.0` | Host bind |
| `JT_API_KEY` | _(trống = không auth)_ | Key chung; nếu đặt thì `/v1/*`, `POST /tts`, `POST /paste` yêu cầu `Authorization: Bearer <key>` |
| `JT_API_OLLAMA_URL` | `http://localhost:11434` | Ollama — CHỈ trên máy chủ |
| `JT_API_MODEL` | `qwen2.5:7b` | Model mặc định cho /ask |
| `JT_API_PUBLIC_URL` | _(lấy từ Host header)_ | Base URL công khai để trả trong `/paste` (vd `https://api.example.com`) |
| `JT_API_FILES_DIR` | `data/jt-api-files` | Thư mục file tĩnh cho `GET /files/...` (mirror do nhóm F chuẩn bị) |
| `JT_API_LYRICS_CACHE_DIR` | `data/jt-api-lyrics-cache` | Cache lời đã tra |
| `JT_API_PASTE_MAX_BYTES` | `1048576` (1 MiB) | Paste tối đa |

## Cài Ollama + pull model — TRÊN SERVER (máy chủ), KHÔNG phải máy bot

```bash
# macOS (máy chủ là Mac): dùng Homebrew hoặc tải app tại https://ollama.com
brew install --cask ollama
# Linux: curl -fsSL https://ollama.com/install.sh | sh
# Chạy Ollama (macOS: mở app Ollama; Linux: ollama serve)
ollama pull qwen2.5:7b
ollama list   # kiểm tra model đã về chưa
```

RAM cần (Ollama, ước tính):

| Model | File model | RAM cần | Ghi chú |
| --- | --- | --- | --- |
| `qwen2.5:7b` (mặc định) | ~4.7 GB | **~8 GB** | Tiếng Việt tốt |
| `qwen2.5:3b` | ~2 GB | ~4 GB | Máy yếu |
| `qwen2.5:1.5b` | ~1 GB | ~2 GB | Máy rất yếu, chất lượng thấp hơn |

## Bot cấu hình (.env — đặt trên MỖI MÁY BOT)

AI qua cơ chế `ASK_PROVIDER_<N>_*` **đã có sẵn** trong bot, không cần đổi
code bot:

```env
# /ask -> jt-api trên máy chủ (thay <server> bằng IP/hostname/Tailscale của máy chủ)
ASK_PROVIDER_1_NAME=jt-api
ASK_PROVIDER_1_KEY=<cùng JT_API_KEY trên server, để trống nếu server không đặt key>
ASK_PROVIDER_1_MODEL=qwen2.5:7b
ASK_PROVIDER_1_BASE_URL=http://<server>:8001/v1

# Service chung (để /checkapi kiểm tra; nhóm H dùng hợp đồng GET /health -> {"ok":true})
JT_API_BASE_URL=http://<server>:8001
```

**Cảnh báo timeout (đã xác minh từ code bot):** `/ask` timeout mặc định
**20s** (`[ai] timeout_ms = 20000` trong `config.toml`, giới hạn cứng của
router là 25s). Model 7B chạy trên máy chủ yếu trả chậm hơn 20s thì bot
cắt trước và báo lỗi — đó là giới hạn của bot, không phải của jt-api.
Muốn chờ lâu hơn: tăng `timeout_ms` trong `config.toml` (tối đa < 25s).

Không tự ý rewire lệnh bot khác sang service: ngoài AI qua `ASK_PROVIDER`
đã có sẵn, các lệnh khác vẫn dùng đường cũ; muốn dùng thêm endpoint nào
(`/dict`, `/tts`, `/paste`, `/lyrics`, `/files`) thì làm theo từng lệnh
riêng sau.

## Endpoints

| Endpoint | Mô tả |
| --- | --- |
| `GET /` | Trang giới thiệu |
| `GET /health` | `{"ok":true}` — hợp đồng cho /checkapi |
| `GET /v1/models` | Danh sách model (model đã cấu hình) |
| `POST /v1/chat/completions` | OpenAI-compat → Ollama `/api/chat`. `stream:true` → 501. Ollama không tới được → 502 JSON rõ ràng |
| `GET /dict?word=yêu` | `{"word","vi","en"}` — tra không dấu cũng ra; không có → 404 + `suggestions` |
| `POST /tts {"text":"..."}` | Audio AIFF từ `say` macOS; `say` không có → 501. Tối đa 2000 ký tự |
| `POST /paste` | JSON `{"text","ttl_seconds?"}` hoặc text thường → `{"id","url","expires_at"}` |
| `GET /p/:id` | Trả raw text của paste |
| `GET /lyrics?track=&artist=[&album=][&duration=]` | Lời đồng bộ (LRC) qua LRCLIB, fallback lyrics.ovh, kèm cache local |
| `GET /files/...` | File tĩnh từ `JT_API_FILES_DIR`, chống path traversal |

### Paste — đã chọn gì

- **RAM-only** (mất khi restart), không ghi file.
- id ngẫu nhiên 24 ký tự hex từ `/dev/urandom` (khó đoán).
- TTL mặc định 24h, tối đa 7 ngày, tối thiểu 60s; tối đa 1 MiB/paste,
  tối đa 1000 paste (đầy thì đuổi mục cũ nhất).

### Lyrics — đã thử thật (2026-12-05)

- **Bundle dataset / dump LRCLIB: KHÔNG được.** Dump SQLite đầy đủ tại
  `https://lrclib.net/db-dumps` nặng **12–26 GB** — không bundle được.
- **LRCLIB API trực tiếp: chạy được** (thử thật bằng curl: Nirvana
  "Come As You Are" trả đủ `syncedLyrics` + `plainLyrics`). Miễn phí,
  không cần key, giới hạn ~45–90 req/phút/IP.
- **Fallback lyrics.ovh: chạy được** (thử thật: Coldplay "Yellow" trả đủ
  lời thường, không đồng bộ).
- **Cache local:** kết quả đã tra lưu JSON vào
  `JT_API_LYRICS_CACHE_DIR`, lần sau trả từ cache.
- Thứ tự: cache → LRCLIB `/get` → LRCLIB `/search` → lyrics.ovh →
  404 (không thấy) / 502 (mạng/upstream lỗi).
- Lưu ý: lời do cộng đồng đóng góp, không có giấy phép nhà xuất bản —
  chỉ dùng nội bộ/bot riêng.

### /files — thư mục chứa gì

`JT_API_FILES_DIR` (mặc định `data/jt-api-files`, service tự tạo nếu chưa
có) chứa **file mirror do nhóm F chuẩn bị** (ảnh/khung, asset web game,
file đính kèm bot cần phát qua HTTP). Service chỉ phát file, không tự
sinh nội dung. Thư mục trống thì `/files/...` trả 404.

### /tts — lưu ý

`say` chỉ có sẵn trên **macOS**. Service chạy trên Linux (VD: VM test)
thì `/tts` trả **501** với lý do rõ ràng. Không thêm binary TTS mới.

## Test

```bash
CARGO_TARGET_DIR=~/.jt-apirieng-jtapi-target cargo test --offline -p jt-api -j 1
```

Test gồm: `GET /health`, paste lưu + đọc lại, AI build params
(model mặc định/ghi đè/thiếu messages/content parts), dict tra có dấu +
không dấu, auth khi có key, chat khi Ollama down → 502, traversal
`/files`, TTS khi không có `say`, lyrics LRCLIB thật + cache (bỏ qua nếu
mạng bị chặn), server qua socket thật.
