# JOHNTRAN — Kiến trúc bot Rust mục tiêu

> Đây là kiến trúc đích của **chính repository JOHNTRAN-JS hiện tại**. Không tạo bot thứ hai và không duy trì hai runtime ở trạng thái cuối. Trong quá trình port, Node.js chỉ là compatibility host tạm thời; sau khi parity và CI đạt, từng adapter/fallback JavaScript được gỡ bỏ.

## 1. Sơ đồ cấu trúc tổng thể

```mermaid
flowchart TB
    Z[Zalo Platform] <--> ZG[Zalo Gateway: HTTP / WebSocket / Session / Cipher]
    subgraph R[JOHNTRAN - một tiến trình Rust]
      BOOT[Bootstrap / Supervisor: Config / Login / Health / Shutdown]
      GATE[Gateway Layer: Cookie / Device / HTTP / WS / Reconnect]
      ING[Ingress Pipeline: Decode / Normalize / Deduplicate / Ordering]
      DISP[Runtime Dispatcher: Commands / Events / Middleware / Permissions]
      Q[Bounded Scheduler: Priority / Per-thread FIFO / Backpressure / Retry]
      APP[Application Services: Command handlers / Event handlers]
      DOM[Domain Core: Game rules / Economy / Moderation / Group and User policy]
      STORE[Storage and Cache: JSON / Supabase adapter / LRU / TTL / Message history]
      MEDIA[Media Runtime: Sticker / Image / Canvas / Audio / Video / Download]
      OUT[Effect Gateway: Send / Reply / Mention / Upload / Group APIs]
      OBS[Observability: Logs / Metrics / Traces / Error journal]
      BOOT --> GATE
      GATE --> ING --> DISP --> Q --> APP --> DOM
      DOM <--> STORE
      APP --> MEDIA
      APP --> OUT
      Q --> OBS
      APP --> OBS
      BOOT --> OBS
    end
    ZG <--> GATE
    OUT --> GATE
    COMPAT[Temporary JS adapter: Promises / existing handlers / N-API bridge]
    COMPAT -. removed module-by-module after parity .-> Q
    COMPAT -.-> APP
    COMPAT -.-> OUT
```

**Nguyên tắc phụ thuộc:** Gateway không biết luật game; Domain không gọi Zalo trực tiếp; handler không tự mở socket hoặc ghi file tùy tiện. Mọi I/O đi qua adapter có timeout, giới hạn đồng thời, retry và cancellation rõ ràng.

## 2. Cấu trúc thư mục Rust dự kiến

```text
src-rust/
├── main.rs                    # entrypoint duy nhất
├── bootstrap/                  # config, login, wiring, shutdown
├── gateway/
│   ├── zalo/                   # auth, cookie/session, device, cipher
│   ├── http/                   # transport, timeout, retry, rate limits
│   ├── websocket/              # handshake, decode, heartbeat, reconnect
│   └── api/                    # message, user, group, upload/download
├── runtime/
│   ├── ingress/                # normalize, dedupe, event ordering
│   ├── dispatcher/             # registry, command/event routing
│   ├── middleware/             # permissions, cooldown, anti, rate limit
│   ├── scheduler/              # global queue, lanes, per-thread FIFO, retry
│   └── context/                # MessageContext, CommandContext, EventContext
├── application/
│   ├── commands/               # command handlers grouped by domain
│   ├── events/                 # event handlers grouped by domain
│   └── services/               # shared business workflows
├── domain/
│   ├── games/                  # Caro, Nối Từ, Sâm, Tiến Lên, Ghép Chữ
│   ├── economy/                # currency, rewards, ranking
│   ├── moderation/             # anti policies and group state
│   ├── identity/               # user/group/permission policy
│   └── menu/                   # command catalog and menu composition
├── infrastructure/
│   ├── storage/                # JSON, Supabase, migrations, backups
│   ├── cache/                  # LRU, TTL, invalidation, message history
│   ├── media/                  # STK, rendering, FFmpeg adapters, providers
│   ├── assets/                 # fonts, frames, themes, stickers
│   └── observability/          # logging, metrics, diagnostics
└── panel/
    ├── api/                   # Rust server-side API and local bridge
    └── static/                # browser assets, isolated from bot runtime
```

Đường dẫn trên là **cấu trúc đích đề xuất**, không phải tuyên bố rằng tất cả thư mục đã được tạo hoặc port xong. Trong lúc chuyển đổi, module Rust vẫn được đặt trong `native/` và `rust/` hiện có; chỉ hợp nhất về cấu trúc đích sau khi ổn định.

## 3. Thuật toán nhận và xử lý một message

```mermaid
sequenceDiagram
    participant Z as Zalo WS/HTTP
    participant G as Gateway
    participant I as Ingress
    participant D as Dispatcher
    participant S as Rust Scheduler
    participant H as Handler/Service
    participant E as Effect Gateway
    Z->>G: frame / API response
    G->>G: decode + validate session
    G->>I: raw event
    I->>I: normalize + deduplicate + order
    I->>D: MessageContext / EventContext
    D->>D: resolve command, middleware, permissions
    D->>S: enqueue(priority, thread_id, job_id)
    S->>S: admission + backpressure + global/lane limits
    S->>H: dispatch admitted job
    H->>H: domain transition + service workflow
    H->>E: typed effect (send/reply/upload/group API)
    E->>G: Zalo request
    G-->>E: acknowledgement / message ID
    E-->>H: result
    H-->>S: completion / failure
    S->>S: release slot + start next FIFO job
```

Một handler không được giữ slot toàn cục khi đang chờ retry delay. Tác vụ nặng đi vào lane riêng; HTTP/control-plane giữ quota độc lập để phản hồi chat không bị chặn bởi FFmpeg hoặc tải file.

## 4. Thuật toán queue và retry

```mermaid
flowchart TD
    A[Job đến] --> B{Valid + dedupe?}
    B -- No --> X[Reject / shared Promise]
    B -- Yes --> C{Còn capacity?}
    C -- No --> Y[Backpressure error]
    C -- Yes --> D[Insert theo priority; FIFO khi priority bằng nhau]
    D --> E{Lane + global slot available?}
    E -- No --> D
    E -- Yes --> F[Run callback / service]
    F --> G{Kết quả}
    G -- Success --> H[Resolve Promise; release slot]
    G -- Permanent error --> I[Reject Promise; release slot]
    G -- Retryable error --> J[Rust tính bounded exponential backoff]
    J --> K[Rust RetryTimer heap: deadline + generation]
    K --> L[Single event-loop wake bridge trong giai đoạn chuyển tiếp]
    L --> M[Rust takeDue: bỏ ticket stale]
    M --> N[Resume job vào priority queue]
    N --> E
    H --> O[Drain next job]
    I --> O
```

### Quy tắc retry

1. Mỗi job giữ retryAttempt, retryDelayMs, retry limit và retryOn.
2. Backoff hiện tại: min(baseDelay × 2^attempt, 10.000 ms).
3. Khi retry được lên lịch, giải phóng worker slot ngay; job vẫn tính vào pending/backpressure.
4. Rust lưu `job_id → deadline/generation` trong min-heap. Reschedule/cancel làm ticket generation cũ mất hiệu lực.
5. `takeDue(now)` chỉ trả deadline thật sự đến hạn; wakeup sớm không thể chạy job.
6. Sau khi đến hạn, job được đưa lại vào lane; priority và FIFO tie-order vẫn được giữ.
7. Trong giai đoạn chuyển tiếp, JS chỉ duy trì một wake handle để Node không thoát khi Promise retry còn chờ. Khi runtime Rust sở hữu event loop/worker lifecycle, bridge này sẽ bị loại bỏ.

## 5. Hợp đồng module

| Hợp đồng | Trách nhiệm |
|---|---|
| `MessageContext` | Message ID, thread ID, sender, content, attachment, mention, timestamp |
| `CommandContext` | Command + args + quyền + config snapshot + effect handle |
| `EventContext` | Event type + normalized payload + idempotency key |
| `JobEnvelope` | ID, lane, priority, thread key, retry policy, deadline, tracing ID |
| `Effect` | Send, reply, reaction, recall, upload, group/user API; domain không tự gọi mạng |
| `StoragePort` | Get/set/delete, version, atomic persistence, migration |
| `Clock` | Monotonic deadline và wall-clock timestamp tách biệt |
| `CancellationToken` | Hủy job, retry, HTTP request, media process và stale callback |
| `Diagnostics` | Queue wait, handler duration, provider latency, retries, drops, memory |

## 6. Chiến lược port và điều kiện gỡ JavaScript

1. Giữ nguyên repository và `main`; không dựng bot/repo thứ hai.
2. Mỗi module có bảng đối chiếu JS → Rust, contract, unit tests, parity tests và rollback path.
3. Rust trở thành nguồn state/decision chính trước; adapter chỉ chuyển dữ liệu/callback.
4. Không xóa fallback khi CI chưa xanh trên addon build và regression suite.
5. Zalo login, WebSocket, cipher và API phải được tái hiện dựa trên fixture thực tế; không giả định protocol.
6. Dữ liệu hiện tại phải đọc/ghi tương thích; backup/migration/restore phải được kiểm thử.
7. Cutover cuối khi Rust tự login, receive/send, dispatch đủ commands/events, lưu dữ liệu, xử lý media, health/restart/update và build được Linux x86_64 + ARM64/Termux.
8. Chỉ khi đạt toàn bộ điều kiện mới gỡ Node.js, N-API bridge, vendor JS client và adapter/fallback server-side.

## 7. Cách đo hiệu năng

Đo riêng từng chặng: gateway decode, ingress queue wait, dispatch, handler CPU, storage, provider HTTP, Zalo send acknowledgement, media process và end-to-end. Báo cáo P50/P95/P99, queue depth, retry count, active lanes, RSS và CPU. Mục tiêu latency phải được xác nhận bằng phép đo thực tế; đổi sang Rust không tự động loại bỏ độ trễ từ Zalo, ISP, HTTP provider hoặc Supabase.

 
### Job cancellation and terminal lifecycle

A queued or delayed-retry job can be cancelled through the Promise returned by `enqueue()` using `.cancel(reason)`. Rust removes the corresponding pending/retrying record, releases pending capacity and drains the next eligible job. A running callback is deliberately **not** reported as cancelled because existing handlers do not yet accept a cooperative cancellation token; its I/O must finish normally. The promise rejects with `AbortError`, the in-flight deduplication key is released, and a delayed retry ticket is removed from the Rust deadline heap. Cancellation of running HTTP/media work will be added only after handlers accept a shared Rust-owned cancellation contract.

 
### JSON writer mutation queue ownership

The Rust `NativeJsonWriterQueue` now stores each mutation payload with its monotonic ticket. The storage Worker no longer maintains a duplicate JavaScript `Map<ticket, message>`; Rust owns FIFO payload storage and the drain lease, while the Worker only pops the next envelope and applies it to the Rust JSON writer. If the payload-owning API is unavailable or fails, remaining Rust envelopes are recovered in FIFO order into the existing compatibility Promise chain. This keeps the Worker adapter during migration but moves queue payload ownership and cleanup into Rust.

 
### Rust JSON mutation application

The storage Worker passes mutation envelopes to `NativeJsonStoreWriter.applyMutation()`. Rust validates the operation, sequence, table and key, ignores stale sequence numbers, and applies the set/delete to the same state that Rust later serializes and flushes. The Worker keeps the compatibility branch for older addons or values outside the serde JSON model; on native conversion failure it exports the complete Rust snapshot before taking over in JavaScript.

 
### Message-cache mutation coalescing

When the native addon is available, `NativeMessageCacheMutationQueue` owns pending message-cache mutations, coalesces repeated message IDs to the newest payload, and preserves first-seen FIFO position. Bounded batches are serialized in Rust and may be written directly as one NDJSON frame by the Rust sidecar adapter. Failed items can be restored to the front without overwriting newer queued values. The JS `Map` is retained only as a compatibility fallback; the live message-cache object remains the JS read mirror until the full storage API is ported.

 
### Message-cache read store

`NativeMessageCacheStore` loads the message-cache file into Rust and owns key lookup, insertion order, set/delete, startup capacity enforcement and old-message pruning. The existing JavaScript API is preserved through a Proxy that routes `cache[id]`, `in`, `Object.keys()`, `Object.hasOwn()`, assignment and delete to the Rust manager. The JS object mirror remains only as a fallback when the native addon is unavailable or rejects a non-JSON value. Snapshot export is reserved for writer failover and shutdown, not for ordinary reads.

