# Lộ trình đưa JOHNTRAN-JS thành bot thuần Rust

> **Đích cuối:** chính bot JOHNTRAN chạy bằng một chương trình Rust. Khi hoàn tất, máy chạy bot không cần Node.js, npm, N-API hay vendor/zalo-client. Đây là cuộc chuyển đổi ngay trong repository DEVTRAN07/JOHNTRAN-JS, không tạo repo/bot thứ hai và không chạy song song hai bot trong production.

## 1. Quy tắc chuyển đổi

1. Đi từng module, từng phần nhỏ; không viết lại toàn bộ bot một lần.
2. Giữ nguyên chức năng, tên lệnh, alias, quyền, cấu hình, dữ liệu cũ, cách phản hồi và hành vi Zalo. Không xóa tính năng chỉ để việc port Rust dễ hơn.
3. Trong giai đoạn chuyển tiếp, JavaScript có thể làm adapter tạm thời để gọi Rust hoặc làm bản đối chiếu. Adapter/fallback không phải kiến trúc đích và phải được gỡ sau khi module Rust đạt parity.
4. Mỗi module chỉ được coi là chuyển xong khi Rust trở thành nguồn xử lý chính, test tương đương đạt, đường dùng JS cũ đã bị loại bỏ và CI xác nhận.
5. Commit trực tiếp lên main, không tạo feature branch. Mỗi nhóm thay đổi phải có commit và báo cáo rõ file nào đã đổi, test nào đã chạy, phần nào còn phụ thuộc.
6. Không chuyển I/O mạng, timer hay xử lý bất đồng bộ sang Rust chỉ vì đổi ngôn ngữ. Phải giữ đúng thứ tự sự kiện, timeout, retry, cancellation và hành vi bên ngoài.
7. Đo thời gian riêng cho xử lý nội bộ, queue, database, Zalo WebSocket/API và media. Rust không thể tự loại bỏ độ trễ từ Zalo hoặc mạng.

## 2. Hiện trạng

Phân loại vai trò bot trong nhóm, so sánh creatorId theo loose equality JavaScript, kiểm tra adminIds theo strict includes và quyết định tri-state admin đã chuyển sang Rust domain-core; JavaScript giữ WeakMap cache theo phiên, TTL, coalescing request, timeout và I/O gọi Zalo getGroupInfo. Bộ chuẩn hóa alias, phát hiện alias xung đột và tạo chỉ mục command cũng đã chuyển sang Rust; JavaScript giữ Map handler thật, WeakMap cache và invalidation khi hot reload. Chỉ mục event subscription, quyết định lọc handler cho từng event/command-message và thứ tự owner được chọn cũng đã chuyển sang Rust; JavaScript giữ module reference, Map cache, Promise callback dispatch và xử lý lỗi.

Repository hiện có các mảnh Rust trong native/ và rust/, nhưng entrypoint và vòng đời bot vẫn là Node.js:

- index.js giám sát tiến trình; JohnTran.js và src/app/startBot.js khởi động bot.
- core/login.js, core/listen.js, core/handle/ và core/runtime/ đảm nhiệm đăng nhập, nhận sự kiện, pipeline và điều phối.
- vendor/zalo-client là SDK JavaScript đang cung cấp đăng nhập, WebSocket và Zalo API.
- plugins/commands/ có 64 file lệnh; plugins/events/ có 9 file sự kiện.
- utils/db.js, core/storage/, worker ghi JSON và adapter Supabase đang giữ dữ liệu.
- core/, src/application/ và panel/ còn nhiều thành phần JavaScript.
- Bộ kiểm thử hiện có 212 file *.test.js; đây là nguồn hợp đồng hành vi để port và đối chiếu trong quá trình chuyển đổi.

Những phần Rust đã có là nền tảng và bước chuyển tiếp, không có nghĩa bot đã chạy thuần Rust:

- Rust command parser.
- Rust Caro engine và Caro session/state service.
- Rust Nối Từ text/session engine và Nối Từ room manager.
- Các phần luật Sâm/Tiến Lên, moderation/domain policy, HTTP policy và STK đã có triển khai Rust ở những phạm vi khác nhau.

**Trạng thái cập nhật 24-11-2026:** các commit gần nhất đã tách `NativeJobQueueScheduler` thành module `job_queue.rs`, bổ sung kiểm tra retry và chuyển chính sách giới hạn CPU cho FFmpeg/worker/media sang `media_resource_limits.rs`. CI run [45365930028](https://github.com/DEVTRAN07/JOHNTRAN-JS/actions/runs/45365930028) xác nhận **success** sau khi 100/100 Rust domain tests, 126/126 game tests, Rust command parser và message-cache sidecar đều pass; N-API addons và Node regression cũng đã được kiểm tra. Tiếp tục giữ repository ở mô hình Node.js + Rust N-API chuyển tiếp; **chưa phải bot thuần Rust**.

**Phạm vi đang làm:** Giai đoạn 1/8 — các state machine/service cốt lõi của Caro, Nối Từ thường/Tốc Độ/phòng/Solo, Sâm, Tiến Lên và Ghép Chữ đã có phần triển khai Rust và adapter tương thích. Ghép Chữ hiện để Rust sở hữu session token, reserve/activate, trạng thái trả lời đang chờ (`replyPending`), profile người chơi, transition đúng/sai/bỏ qua, expiry ticket và quyết định kết thúc; Rust từ chối callback sớm/cũ hoặc callback đến khi còn processing/replyPending. Chuẩn hóa đáp án, entropy chọn/xáo từ và dựng puzzle cũng chạy ở Rust. Bốn cache từ điển Ghép Chữ đã chuyển TTL/LRU/giới hạn dung lượng sang Rust. **Caro, Sâm, Tiến Lên, Nối Từ Tốc Độ, Ghép Chữ và Solo Bot dùng chung một `NativeGameTimerScheduler`**: Rust sở hữu deadline/generation/cancel trên toàn bot; từng service có namespace riêng để không va khóa khi cùng một nhóm mở game khác nhau. Khi Rust background wake worker bật, chỉ một worker Rust đánh thức mọi game; khi tắt, chỉ còn một Node wakeup chung. Node vẫn giữ callback và side-effect Zalo. Phần nhắc 30/50 giây của Solo Bot dùng các key riêng, còn expiry Nối Từ/Ghép Chữ vẫn xác thực deadline/token/session ở Rust. Các timer xóa file Canvas và những timer tiện ích không thuộc vòng đời game vẫn ở Node. `NativeGameTimerScheduler` có worker đánh thức nền bằng thread Rust + N-API ThreadsafeFunction. Bootstrap của bot nay bật worker Rust mặc định trước khi load command/event; đặt `JT_RUST_GAME_TIMER_RUNTIME=0` để quay về một Node wakeup duy nhất, hoặc `JT_RUST_GAME_TIMERS=0` để tắt native timer scheduler. Nếu addon thiếu/không load được, adapter tự fallback về Node wakeup. Chưa có bộ đánh thức Tokio độc lập; cần soak test trên thiết bị chạy thật trước khi gỡ callback/adapter Node.

Các phần **chưa chuyển sang Rust** gồm HTTP transport thực của dictionary/service, timer scheduler thực thi, Zalo login/cookie/session, WebSocket handshake/cipher/reconnect, Zalo send/receive API, dispatcher/runtime, nhiều command/event, media pipeline và supervisor/update/panel. Không đánh dấu bất kỳ giai đoạn nào hoàn tất chỉ vì đã có crate hoặc N-API wrapper; phải có parity test, CI và loại bỏ đường JS tương ứng.


**Cập nhật 25-11-2026 — chuyển quyết định Database config sang Rust:** `config_service.rs` bổ sung bộ chọn driver JSON/Supabase; mặc định vẫn là JSON, Supabase chỉ được chọn khi có đủ hai opt-in, URL và service key. `utils/db.js` chỉ truyền các biến môi trường allow-list sang Rust rồi khởi tạo adapter; giữ lối tương thích khi tắt `JT_RUST_CONFIG_CORE=0` hoặc chạy addon cũ. Bộ kiểm thử Rust bao phủ cấu hình thiếu key, key mới/legacy, driver lạ và cấu hình xung đột.

**Cập nhật 25-11-2026 — tách lõi Storage schema sang Rust module riêng:** `native/domain-core-rs/src/storage_schema.rs` nay trực tiếp sở hữu chuẩn hóa các bảng JSON, kiểm tra cấu trúc, đếm bản ghi, serialize có format và atomic replace. `lib.rs` chỉ ghép N-API/export và writer manager; `schema.js` giữ việc duy trì object identity tương thích với các caller JavaScript, nhưng khi bật Rust sẽ không âm thầm tính lại bằng JS nếu thao tác native lỗi. Chế độ `JT_RUST_STORAGE_SCHEMA=0` vẫn là opt-out có chủ đích để kiểm thử/rollback; các record cũ và custom `toJSON` vẫn được bảo toàn qua đường compatibility. Đây là một module đầu của Giai đoạn 2, **chưa** đồng nghĩa storage/database runtime đã thuần Rust.

## 3. Các giai đoạn chuyển đổi

### Giai đoạn 0 — Khóa hợp đồng hành vi và nền tảng kiểm thử

- Kiểm kê toàn bộ command, event, service, storage schema, Zalo API đang dùng và các luồng đăng nhập.
- Lập fixture đầu vào/đầu ra cho message, event Zalo, lỗi, phân quyền, dữ liệu và media.
- Chuẩn hóa các hợp đồng Rust cho Message, Thread, User, Attachment, Mention, CommandContext, EventContext và kết quả gửi tin.
- Mỗi module có bảng: file JS hiện tại → module .rs thay thế → dữ liệu vào/ra → test parity → điều kiện xóa JS.
- Thiết lập benchmark baseline trước khi thay đổi.

**Hoàn tất khi:** có danh mục module và test hồi quy đủ để chứng minh không mất chức năng.

### Giai đoạn 1 — Hoàn thành domain và toàn bộ game service

Các state machine/service cốt lõi hiện đã có triển khai Rust và đều có bước smoke test trong CI:

- Caro: state bàn cờ, lượt, điều kiện thắng/hòa, timeout ticket/generation và quản lý phòng.
- Nối Từ: engine văn bản, AI decision, session thường/Solo, game Tốc Độ và room manager; Node vẫn giữ dictionary HTTP động và Zalo effects.
- Sâm/Tiến Lên: parser, luật, chia bài, chọn lượt, play/pass/leave/finish và timeout/token; Node vẫn giữ timer scheduler cùng các side-effect gửi bài/ảnh.
- Ghép Chữ: session, profile, replyPending, submit/skip, expiry ticket và puzzle helpers; cache từ điển đã dùng Rust LRU, nhưng HTTP transport vẫn là JS.

Phần còn lại của Giai đoạn 1 là hoàn tất game runtime chung bằng Rust async, chuyển persistence/ranking cần thiết vào Rust, kiểm tra event ordering/soak test, rồi xóa từng state Map/Set và adapter JS tương ứng sau khi parity đạt. Registry timer hiện hỗ trợ batch schedule/cancel nguyên tử trong một lần N-API: Rust xác thực toàn batch trước khi mutation, cấp generation theo thứ tự, compact heap một lần và đánh thức worker một lần. Shared JS adapter cung cấp `scheduleMany/cancelMany`; Solo Nối Từ đăng ký/hủy ba mốc sleepy/afraid/expiry theo batch thay vì nhiều lần gọi scheduler. Node vẫn giữ callback và side-effect Zalo; Rust tiếp tục xác thực generation/token/deadline để timer cũ không tác động nhầm session mới.

**Hoàn tất khi:** Rust runtime tự sở hữu vòng đời state/timer của các game đã port; command/event không cần sửa state JavaScript để hoàn tất ván; persistence/ranking có parity và CI/soak test chứng minh không mất dữ liệu hoặc callback.

### Giai đoạn 2 — Storage, config, cache và dữ liệu

Port các thành phần nền tảng:

- Đọc/kiểm tra config, biến môi trường, đường dẫn account/cookie và bootstrap.
- JSON store, atomic write, worker/queue ghi dữ liệu và schema.
- Cache RAM, cache user/group/thread, TTL, deduplication và invalidation.
- Adapter dữ liệu cho JSON và Supabase; giữ nguyên tên bảng, key, format dữ liệu và quy tắc merge cũ.
- Message cache, topchat history, group state, user state và dữ liệu ranking.
- Migration/backup/restore để bản Rust đọc được dữ liệu đang dùng; có kiểm tra checksum và phương án quay lại dữ liệu trước migration.

Dùng async I/O và bounded queue; không serialize cả store lớn trên đường nhận message.

**Hoàn tất khi:** bot Rust có thể khởi động, đọc/ghi và khôi phục dữ liệu thực mà không gọi utils/db.js hoặc JSON worker Node.

### Giai đoạn 3 — Thay thế Zalo Client bằng Rust (đường găng)

Đây là phần rủi ro và quan trọng nhất vì bot phải kết nối được Zalo trước khi có thể chạy độc lập.

Port từ hành vi hiện tại của vendor/zalo-client và core/login.js, core/listen.js, core/message.js, core/http/:

1. Cookie/session, account file, device info/IMEI, thông tin xác thực CK nếu luồng hiện tại hỗ trợ, login QR và lưu trạng thái đăng nhập.
2. HTTP transport, cookie jar, request signing/headers, nén/giải nén và kiểm soát timeout.
3. WebSocket handshake, cipher/key bootstrap, decode event, thứ tự DM/group, ping/heartbeat và reconnect.
4. Gửi tin nhắn văn bản, mention, reply, reaction, thu hồi, chỉnh sửa và các message type hiện bot đang sử dụng.
5. Group/user APIs: thông tin nhóm, thành viên, quyền admin, invite, kick, quản trị và các API được command/event dùng.
6. Upload/download attachment, ảnh, sticker, voice, video và mapping message ID.
7. Rate limit, retry, backoff, cancellation, lỗi phiên đăng nhập và khôi phục kết nối.

Không giả định protocol chỉ từ tên hàm SDK. Mỗi API phải có fixture request/response đã quan sát được, test decode/encode, kiểm tra thứ tự event và chạy thử trên tài khoản/nhóm thử nghiệm. Chỉ chuyển traffic sang Rust sau khi chứng minh login, reconnect, receive và send parity.

**Hoàn tất khi:** Rust tự đăng nhập và giữ kết nối Zalo; bot nhận và gửi được các loại message đang hỗ trợ mà không nạp zalo-client hay dùng WebSocket Node.

### Giai đoạn 4 — Runtime, command/event dispatcher và middleware

Chuyển các file lõi thành module Rust:

- src/app/startBot.js, core/bootstrap.js: composition root/startup.
- core/handle/handleCommand.js, src/application/commands/registry.js, dispatcher.js: parse, resolve alias, permission, cooldown, acknowledgement, error handling và dispatch.
- core/listen.js, core/handle/handleEvent.js, src/application/events/registry.js, threadQueue.js: nhận message, phân loại event, chống dispatch trùng, ordering và queue theo nhóm.
- Middleware quyền admin/support/group admin, rate limiter, anti protection, welcome/bye, anti-recall và bot on/off.
- Logger, error journal, metrics, health, restart policy và graceful shutdown.

**Hoàn tất khi:** luồng message từ WebSocket tới handler và trả message về Zalo chạy trong Rust; không còn dispatcher/listener Node.

### Giai đoạn 5 — Chuyển từng command và event sang .rs

Giữ danh sách cũ để không bỏ sót tính năng. Chuyển từng lệnh hoặc nhóm lệnh nhỏ, test xong mới sang nhóm kế tiếp.

Thứ tự ưu tiên:

1. Lệnh nền tảng: menu, help, status, stats, bot, cmd, events, jobs, restart, update.
2. Nhóm người dùng/nhóm: profile, ID, get link, welcome/bye, topchat, quản trị nhóm.
3. Moderation: toàn bộ anti*, anti-link, anti-recall, anti-spam, anti-file/photo/video/voice/sticker và các event liên quan.
4. Game: caro, noi, noitu, sam, tlmn và các event game tương ứng.
5. Media: sticker/avatar, ảnh, nhạc/SoundCloud, TikTok, video, voice, lyric và download.
6. Các lệnh tiện ích, tự động gửi, spam, thống kê, cấu hình và phần còn lại trong 64 command file.

Không chuyển plugin bằng cách chỉ gọi lại JS từ Rust. Mỗi handler cuối cùng phải có implementation Rust thực sự; dữ liệu CommandContext/EventContext thay thế các object global.* phụ thuộc Node.

**Hoàn tất khi:** toàn bộ lệnh và event được đăng ký, điều phối và thực thi bằng Rust; không còn require() plugin JavaScript.

### Giai đoạn 6 — Media, STK, ảnh, video, audio và download

- Tiếp tục hoàn thiện compositor STK Rust, avatar frame, WebP/GIF và asset pipeline.
- Chuyển render canvas/menu/card sang Rust; giữ đúng kích thước, font, hiệu ứng, layout và đầu ra đã có.
- Port metadata, parsing, provider adapters, download queue và giới hạn tài nguyên.
- Dùng thư viện Rust phù hợp; với FFmpeg có thể gọi binary hệ thống qua process adapter trong Rust nếu cần codec đầy đủ. Không coi việc gọi FFmpeg là giữ Node.js.
- Bắt buộc có timeout, file cleanup, bounded concurrency, RAM limit và kiểm tra file quá lớn.
- Port từng provider (SoundCloud, TikTok và các nguồn đang hỗ trợ) với fixture thực tế; không tự ý bỏ provider đang có.

**Hoàn tất khi:** command media không phụ thuộc canvas, jimp, fluent-ffmpeg, axios hay các thư viện Node.

### Giai đoạn 7 — Supervisor, update, health và panel

- Thay index.js supervisor, tiến trình restart/backoff và JohnTran.js bằng Rust process supervisor.
- Thay health server, metrics, local panel bridge và API quản lý bot bằng Rust.
- Chuyển chức năng cập nhật: kiểm tra release/commit, tải bản build phù hợp, backup config/data, thay binary an toàn và rollback nếu health check lỗi.
- Port backend của panel/server.js và core/panelBridge.js; giữ tương thích API/route để giao diện quản trị không mất tính năng.
- Frontend HTML/CSS/JS tĩnh chỉ là tài nguyên trình duyệt, không phải runtime bot. Nếu yêu cầu xóa cả JavaScript phía giao diện, đó là phạm vi riêng sau khi bot server đã thuần Rust.

**Hoàn tất khi:** toàn bộ tiến trình server-side của bot và panel có thể chạy mà không cần Node.js.

### Giai đoạn 8 — Cutover sang bot thuần Rust và loại bỏ JavaScript runtime

Chỉ làm khi tất cả giai đoạn trên đạt:

- Tạo entrypoint Rust chính thức trong chính repository này và đổi hướng dẫn chạy sang binary/Cargo.
- Chạy toàn bộ regression, protocol, command/event, storage migration, media và soak test dài ngày.
- Kiểm tra reconnect, restart, login persistence, event ordering, data recovery, RAM/CPU và xử lý lỗi.
- Build/kiểm thử các mục tiêu thực tế: Linux x86_64, Linux ARM64 và Android/Termux ARM64; build binary đúng nền tảng, không sao chép .node hoặc binary macOS sang Android.
- Xóa native/ N-API bridge sau khi không còn consumer; xóa dependency Node, vendor/zalo-client, JS bot handlers, compatibility adapters, fallback và script Node chỉ dùng cho runtime.
- Cập nhật tài liệu triển khai để không còn yêu cầu npm install, npm run build:native hay npm start.

**Điều kiện chốt:** binary Rust tự đăng nhập, nhận/gửi event, thực thi đủ command/event, đọc/ghi dữ liệu, xử lý media, tự giám sát và khởi động lại. Không cần cài Node.js hoặc npm trên máy chạy bot.

## 4. Cách làm cho từng module

Mỗi lượt chuyển module sẽ thực hiện theo chu trình:

1. Đọc toàn bộ implementation JS hiện tại và test liên quan.
2. Xác định contract: input, output, side effect, thứ tự async, lỗi và state.
3. Viết implementation .rs ở vị trí module tương ứng trong cấu trúc Rust của cùng repository.
4. Thêm unit test Rust và parity test với hành vi cũ.
5. Nối adapter chuyển tiếp để bot hiện tại vẫn chạy trong giai đoạn đó.
6. Chạy cargo fmt, cargo test, N-API/integration tests và test hồi quy Node hiện hữu.
7. Commit trực tiếp main; báo cáo module đã thay, test pass/fail, điều kiện còn thiếu.
8. Khi một cụm module đã chuyển ổn định, xóa implementation/fallback JS tương ứng, không giữ hai bản vô thời hạn.

Không chuyển sang module tiếp theo nếu module hiện tại làm hỏng chức năng cũ hoặc chưa rõ nguyên nhân khi test thất bại.

## 5. Cổng chất lượng và hiệu năng

- **Tương thích:** cùng input phải tạo cùng kết quả, message, permission decision, data mutation và error code.
- **Độ bền:** không mất dữ liệu khi restart; ghi file atomic; có backup và migration kiểm soát.
- **Đồng thời:** event ordering đúng; queue có giới hạn; task nặng không chặn nhận message.
- **Tài nguyên:** giới hạn RAM, file size, task/media concurrency và tránh leak timer/worker.
- **Bảo mật:** không log cookie, CK, token hay thông tin xác thực; bảo vệ panel và local bridge.
- **Hiệu năng:** benchmark trước/sau theo từng module. Tách Rust CPU time khỏi thời gian chờ Zalo, HTTP, Supabase, upload/download.
- **Vận hành:** login/reconnect/health/restart/update/rollback được test trên thiết bị triển khai thật.

## 6. Thứ tự làm tiếp theo

1. Chuyển per-thread FIFO admission/ordering sang `NativeThreadQueueScheduler`; tiếp tục chuyển transport message queue/Promise chain, callback lifecycle và khôi phục mutation pending sang Rust; kiểm tra crash/restart và dữ liệu pending.
2. Hoàn thành game runtime Rust async: scheduler deadline, cancellation/generation, cleanup, persistence và ranking; xóa timer/state JS theo từng game sau parity.
3. Port HTTP client thực cho dictionary/API động, sau đó chuyển tiếp các cache còn lại và message/topchat cache.
4. Chuyển nốt group/user/moderation state và các game/event chưa có Rust service.
5. Port Zalo login/session/cookie, HTTP/WebSocket/cipher/reconnect và send/receive API theo fixture protocol đã quan sát.
6. Thay dispatcher/runtime, port command/event từng module và gỡ adapter/fallback JS tương ứng.
7. Port media/STK, supervisor/update/health/panel và kiểm thử ARM64/Termux.
8. Cutover sang binary Rust và gỡ Node.js/N-API chỉ sau khi đạt toàn bộ điều kiện.

**Không có bước tạo bot mới, không tạo nhánh Git và không bỏ chức năng đang có. Đích duy nhất là thay dần phần thực thi của JOHNTRAN hiện tại cho đến khi bot chạy thuần Rust.**

## Cập nhật 24-11-2026 — bộ hẹn giờ retry tập trung bằng Rust

Đã thêm `NativeJobRetryScheduler` trong `native/domain-core-rs/src/retry_timer.rs`. Rust sở hữu deadline, generation token, heap theo thứ tự deadline, vô hiệu hóa ticket cũ sau reschedule/cancel và compact heap để metadata không tăng không giới hạn. `core/jobQueue.js` không còn tạo một Node timeout cho từng retry khi Rust queue đang hoạt động; thay vào đó mọi retry được đăng ký vào một lịch Rust và chỉ còn một Node wakeup handle để giữ event loop sống, lấy danh sách job đến hạn rồi tiếp tục Promise/callback hiện tại. Khi addon hoặc bridge lỗi, deadline còn lại được chuyển sang Node timeout để không làm Promise treo.

Đây là bước chuyển tiếp có chủ đích: **quyết định deadline retry và tính hợp lệ của ticket đã nằm ở Rust; Node chỉ còn cầu đánh thức event loop và gọi callback JavaScript**. Chưa loại bỏ Node runtime và chưa đánh dấu job queue thuần Rust. Rust unit tests kiểm tra deadline ordering, early wake, cancel/reschedule, heap compaction và clear; Node regression kiểm tra retry thực tế nhiều job.

Sơ đồ kiến trúc đích, luồng nhận event, thuật toán queue/retry và ranh giới tương thích tạm thời được mô tả tại [RUST_ARCHITECTURE.md](RUST_ARCHITECTURE.md).

Cổng tiếp theo của cụm queue: chuyển callback lifecycle/acknowledgement và cancellation token vào Rust, rồi port các cache/message state mà không thay đổi API Zalo hoặc hợp đồng command/event.

 
## Cập nhật 24-11-2026 — hủy job đang chờ

`NativeJobQueueState::cancel_pending` được bổ sung để hủy job đang nằm trong hàng đợi hoặc đang chờ retry, giải phóng đúng pending counter và cho phép scheduler chạy job kế tiếp. Promise do `enqueue()` trả về có thêm phương thức tương thích `.cancel(reason)`; Promise từ enqueue trùng khóa vẫn dùng chung promise và cùng quyền hủy. Hủy job đang chạy trả về `false` vì handler hiện tại chưa nhận cancellation token hợp tác; không giả vờ dừng một HTTP request hoặc tiến trình media đang thực thi. Hủy retry sẽ đồng thời xóa deadline Rust hoặc Node fallback timer, xóa in-flight key và reject bằng `AbortError`.

Rust unit tests và Node regression mới khóa ba hành vi: hủy pending giải phóng capacity, không báo hủy nhầm job đang chạy và hủy retry không chạy lần thứ hai.

 
## Cập nhật 24-11-2026 — chuyển payload JSON writer queue sang Rust

`NativeJsonWriterQueue` đã được mở rộng để lưu payload mutation trực tiếp cùng ticket trong Rust (`pushMutation/popMutation`). Worker không còn giữ `queuedMessages: Map<ticket, message>`; giờ Rust sở hữu ticket, FIFO, payload và drain lease. Worker chỉ lấy envelope kế tiếp và áp dụng vào `NativeJsonStoreWriter`. Khi addon cũ/không hỗ trợ API mới hoặc bridge lỗi, các payload còn lại được khôi phục theo FIFO vào compatibility Promise chain; không thay đổi thứ tự ghi và durable flush barrier.

Đã thêm Rust unit test cho FIFO payload, clear và dọn payload; Node N-API regression kiểm tra round-trip payload nguyên vẹn. Phần còn ở Node là Worker event loop, message dispatch, acknowledgement, timeout và I/O lifecycle; chưa xóa Node Worker.

 
## Cập nhật 24-11-2026 — Rust tự áp dụng mutation JSON

`NativeJsonStoreWriter.applyMutation(envelope)` được bổ sung. Rust nhận trực tiếp operation, sequence, table, key và record; tự kiểm tra giao thức, bỏ qua mutation cũ/trùng revision, áp dụng set/delete và cập nhật revision trên cùng một state dùng để flush. Worker không còn phải parse và điều phối protocol khi Rust writer hỗ trợ API này. Nếu payload nằm ngoài mô hình serde JSON hoặc addon cũ không có API mới, Worker xuất snapshot Rust hiện tại rồi tiếp tục bằng compatibility path để không mất dữ liệu.

Đã thêm N-API regression cho set/delete, stale sequence, operation sai, table rỗng và sequence không nguyên. Worker event loop, timer flush, acknowledgement và shutdown vẫn còn ở Node; chưa loại bỏ Node Worker.

 
## Cập nhật 24-11-2026 — chuyển bộ gộp mutation message-cache sang Rust

Thêm `NativeMessageCacheMutationQueue` trong `native/domain-core-rs/src/message_cache_queue.rs`. Rust giữ pending payload, coalesce theo message ID, thay payload thành bản mới nhất mà không đổi vị trí FIFO, tạo batch có giới hạn và khôi phục mutation thất bại lên đầu hàng đợi mà không ghi đè bản mới hơn. Khi đi cùng sidecar Rust, batch JSON do Rust tạo được ghép trực tiếp thành một NDJSON frame, tránh parse rồi stringify lại ở adapter. JavaScript `Map` chỉ còn là fallback khi addon tắt/không được build; object cache đọc nóng vẫn là mirror JS ở giai đoạn chuyển tiếp.

Đã thêm Rust unit tests và N-API regression cho coalescing, latest-value-wins, FIFO, batch size, restore/skip-newer và clear. Đây chưa phải chuyển toàn bộ message-cache storage sang Rust: cache lookup/mirror, child-process lifecycle và flush acknowledgement vẫn còn ở JS.

 
## Cập nhật 24-11-2026 — chuyển message-cache read path sang Rust

Thêm `NativeMessageCacheStore` trong `native/domain-core-rs/src/message_cache_store.rs`. Rust tự đọc file cache lúc khởi tạo, giữ các entry trong ordered map, cung cấp get/has/keys/set/delete, refresh insertion order, eviction giới hạn 50.000 phần tử và prune tin quá hạn. JavaScript vẫn nhận cùng hình dạng API object qua Proxy; các thao tác `cache[id]`, `Object.keys`, `Object.hasOwn`, `in`, set và delete được chuyển tới Rust. Chỉ khi addon không có hoặc không thể nhận một giá trị ngoài JSON thì mới xuất snapshot và chuyển về JS mirror.

Snapshot Rust chỉ được materialize sang JS trong failover/backup/shutdown; đọc từng key bình thường không serialize toàn bộ file. Sidecar writer và Node Worker fallback vẫn giữ nguyên để bảo vệ persistence. Đã thêm unit tests Rust và N-API tests cho load, lookup, thứ tự cập nhật, capacity eviction, startup trim, timestamp giây/millisecond/microsecond và delete.



## Cập nhật 24-11-2026 — Rust sở hữu revision và flush bền vững của message-cache

Sidecar `rust/message-cache` nay tự quản lý revision hiện tại, revision đã lưu và cờ dirty. ACK của `flush` chỉ được trả về sau khi Rust tuần tự hóa snapshot, ghi file tạm, `sync_all`, rename nguyên tử và (trên Unix) đồng bộ thư mục cha. ACK kèm `revision`, `persistedRevision`, `fileSynced`, `directorySynced`, `dirty` và `durable`; lỗi ghi không xóa trạng thái dirty nên có thể thử lại. Flush khi không có thay đổi chỉ trả ACK, không serialize/ghi lại toàn bộ cache.

Đã bổ sung Rust tests cho revision/ACK, đọc lại snapshot sau flush, bỏ qua lần ghi không thay đổi và giữ dirty khi atomic rename thất bại; tích hợp Node kiểm tra giao thức sidecar thực tế. Lớp Node vẫn chịu trách nhiệm spawn child process, timeout, ghép promise với ACK và giữ Node Worker fallback. Vì vậy persistence engine và xác nhận revision đã chuyển sang Rust, nhưng process supervision/flush waiter chưa chuyển; đây vẫn là kiến trúc chuyển tiếp, chưa phải bot thuần Rust.


## Cập nhật 24-11-2026 — gộp command authorization fast path vào Rust

Thêm `permission_evaluate_command_gate`: Rust xử lý role + các chính sách nhóm đồng bộ trong **một lần gọi N-API**, thay vì hai lần gọi tách biệt (`permission_check_command_role` và `permission_evaluate_group`). Command pipeline dùng gate kết hợp và ghi một stage `authorization-group-policy` duy nhất trong metrics (thay cho hai stage riêng authorization/group-permission); vẫn giữ nguyên thứ tự ưu tiên: role trước, sau đó admin-only, support-only và box-only. Tin riêng không bị áp chính sách nhóm.

Với `box_only` khi trạng thái trưởng/phó nhóm chưa được xác minh, Rust trả mã riêng `needs-group-admin-lookup`; Node vẫn gọi đường Zalo `getGroupInfo` và chỉ tiếp tục khi xác minh thành công. Không biến trạng thái thiếu thông tin thành quyền admin. Có Rust unit tests, Node parity tests đối chiếu toàn bộ kết quả fallback/Rust và một microbenchmark so sánh hai N-API calls với một combined call.

Đây là tối ưu chi phí xử lý cục bộ trên command hot path, **không làm giảm thời gian round-trip tới máy chủ Zalo**. Mục tiêu dưới 1 giây phải đo cả receive-to-first-send-start và thời gian send API thực tế; không thể khẳng định chỉ từ benchmark nội bộ.


## Cập nhật 24-11-2026 — tách độ trễ bot khỏi độ trễ Zalo trong /stats

Bổ sung ba phép đo vào card `/stats`: (1) từ lúc bot nhận WebSocket tới lúc bắt đầu gọi send API, (2) từ lúc nhận tới khi send API hoàn tất, (3) tuổi tin nhắn Zalo khi WebSocket giao tới bot. Card vẫn hiển thị event-loop P95/P99, các stage listener và API Zalo. Nhờ đó có thể phân biệt xử lý cục bộ chậm, event loop bị chặn, WebSocket giao tin trễ và API gửi trả lời chậm. Số liệu được lấy từ metrics sẵn có, không thêm network call lên đường nhận lệnh.


## Cập nhật 24-11-2026 — gộp group message admission vào một Rust call

Thêm `group_message_admission` trong Rust domain core. Listener nhận kết quả `[botEnabled, allowControl]` từ một lần N-API thay vì gọi riêng trạng thái bot, kiểm tra `/bot on/status`, rồi command pipeline gọi thêm group check lần nữa. Listener truyền cờ `groupGatePassed` chỉ sau khi đã kiểm tra gate; `handleCommand` vẫn giữ kiểm tra cũ cho mọi caller không đến từ listener. Khi bot OFF, chỉ `/bot on` và `/bot status` được phép đi tiếp; các lệnh/tin khác vẫn bị chặn trước handler.

Đã thêm Rust test cho nhóm ON/OFF, prefix, chữ hoa/thường, Unicode whitespace, `/bot off` và lệnh không hợp lệ; Node parity test so với fallback và benchmark ba N-API calls cũ với một Rust call mới.


Panel rebuild regression now verifies the combined Rust group admission in the listener and confirms direct/legacy handleCommand calls retain the original canRunCommandInGroup guard.


## Cập nhật 24-11-2026 — đo độ trễ theo từng command và từng pha SDK Zalo

Card `/stats` và bản text fallback nay hiển thị P95 receive-to-send-start, receive-to-send-complete theo từng command, cùng P95 các pha nội bộ của SDK Zalo. Kết hợp với API method P95 và message age khi nhận, dữ liệu cho phép khoanh vùng lệnh đang chờ xử lý nội bộ, đang đợi SDK/network, hay WebSocket đã giao tin trễ. Việc đọc các bộ đếm này chỉ xảy ra khi gọi `/stats`, không thêm I/O hay request lên đường command thông thường.

Đây là bước quan sát trước khi thay thế Zalo SDK; không tuyên bố nó tự làm giảm network latency. Những thao tác auth/session, request serialization/signature và WebSocket cần được port theo giao thức có kiểm thử đối chiếu, không được thay bằng transport phỏng đoán.


## Cập nhật 24-11-2026 — gộp nhận diện admin/support và command gate vào Rust

Thêm `permission_evaluate_user_command_gate`: một N-API call nhận UID cùng các danh sách admin/support, Rust tính cờ admin/support rồi xét role, admin-only, support-only và box-only. Trước đây pipeline gọi riêng hai phép tra requester (admin, support), sau đó gọi gate; nay command hot path chỉ cần một lần qua N-API. Rust trả về quyết định cùng hai cờ role để tái sử dụng nếu cần xác minh box-only.

Giữ nguyên thứ tự bảo vệ: sensitive admin-group allow-list vẫn được kiểm tra trước; role denial vẫn ưu tiên hơn group switches; private-message không áp chính sách nhóm; box-only khi trạng thái trưởng/phó chưa rõ vẫn bắt buộc live lookup Zalo. JS fallback độc lập được giữ cho môi trường không có addon và test parity bao phủ UID chuỗi/số, admin/support, role và box-only. Benchmark bổ sung so sánh ba N-API calls cũ với một combined call.

Tối ưu này giảm số lần qua ranh giới Node↔Rust trên mỗi lệnh; nó không làm giảm độ trễ mạng Zalo hay thời gian bên trong plugin command.


## Cập nhật 24-11-2026 — chuyển giải mã WebSocket Zalo sang Rust

Thêm crate N-API độc lập native/zalo-wire-rs. Với frame AES-GCM (encrypt type 2/3), Rust giải mã theo bố cục 16-byte IV, 16-byte AAD và ciphertext/tag; type 2 giải nén zlib/gzip/raw-deflate có giới hạn 64 MiB. Công việc chạy bằng AsyncTask ngoài luồng sự kiện Node. JSONBig.parse và việc tạo model/emit event vẫn ở SDK JS để bảo toàn ID số lớn và hợp đồng hiện có.

SDK truyền decoder theo option của client. Nếu addon không build được, bị tắt bằng JT_RUST_ZALO_WIRE=0, hoặc Rust decoder trả lỗi, SDK quay về WebCrypto/zlib hiện có. CI có fixture AES-GCM tạo từ Node, so sánh Rust/JS cho payload nén và không nén, kiểm tra tag xác thực sai và giới hạn giải nén. Các phase ws-decode-rust, ws-aes-gcm, ws-inflate, ws-json-big-parse được ghi vào metrics SDK.

Đây là bước chuyển mật mã/giải nén WebSocket, chưa phải toàn bộ WebSocket client: Node vẫn sở hữu socket, reconnect, JSONBig và dispatch. Hiệu quả dưới 1 giây vẫn cần đo trên Termux và mạng Zalo thật.


## Cập nhật 24-11-2026 — Rust sở hữu hủy tác vụ đang chờ trong per-thread FIFO

`NativeThreadQueueScheduler.cancel(taskId)` được bổ sung. Rust xác định trạng thái active/pending và chỉ xóa tác vụ còn nằm trong hàng chờ; tác vụ đã chạy trả về `task-running` và không bị báo hủy giả. Task ID được giải phóng sau khi hủy để có thể tái sử dụng, các tác vụ còn lại vẫn giữ FIFO.

Adapter `src/application/events/threadQueue.js` hỗ trợ thêm `promise.cancel(reason)` và tùy chọn `{ signal: AbortSignal }`. Khi một tác vụ còn pending bị hủy, Promise bị reject với `AbortError`, callback bị loại khỏi mirror JS và lane tiếp tục chạy bình thường. Signal đã abort trước khi enqueue không tạo lane. Callback đang chạy vẫn do Node thực thi và không thể bị dừng cưỡng bức; đây là ranh giới tương thích được giữ rõ ràng để không làm hỏng I/O hiện hữu.

Rust unit tests bao phủ hủy giữa FIFO, không hủy tác vụ active/unknown và tái sử dụng task ID. Node regression bao phủ cancel trực tiếp, AbortSignal, pre-aborted signal và đảm bảo callback đang chạy hoàn tất bình thường. Bước kế tiếp của queue là đưa callback acknowledgement/lifecycle và cancellation token hợp tác vào hợp đồng handler Rust trước khi gỡ callback Map/Promise adapter.


## Cập nhật 24-11-2026 — xác nhận FIFO trước khi settle Promise

Adapter per-thread queue nay gọi Rust `finish(taskId)`, áp dụng kết quả chuyển lane và khởi động callback kế tiếp trước khi resolve/reject Promise hiện tại. Khi Promise của callback cuối cùng đã settle, lane Rust và mirror JS đã được đóng/dọn; caller không còn quan sát thấy Promise hoàn tất trong khi queue vẫn giữ trạng thái active cũ. Với callback lỗi, quy tắc vẫn giữ nguyên: Rust advance FIFO trước rồi mới reject Promise; lỗi nghiệp vụ không làm dừng lane.

Đây vẫn là adapter chuyển tiếp: callback thực tế là closure JavaScript và được thực thi ở Node. Phần đã chuyển sang Rust là admission, active/pending state, cancel, finish acknowledgement và xác định callback ID kế tiếp.


## Cập nhật 24-11-2026 — batch game timer operations trong Rust

`NativeGameTimerScheduler` nay cung cấp `scheduleBatch` và `cancelBatch`. Rust parse và xác thực toàn bộ danh sách trước khi sửa state: key rỗng, key trùng, timestamp không hợp lệ hoặc generation cạn đều làm cả batch bị từ chối mà không áp dụng một phần. Schedule batch cấp generation theo thứ tự đầu vào, ghi heap và compact một lần; cancel batch loại key trùng và compact một lần. N-API giữ một lock cho cả batch và chỉ notify worker một lần.

Adapter `gameTimerScheduler.js` thêm `scheduleMany/cancelMany` cho scheduler toàn cục lẫn namespace. `plugins/commands/noitu.js` nay đăng ký ba mốc sleepy/afraid/expiry của lượt Solo trong một batch và hủy cả ba bằng một batch; expiry retry vẫn schedule riêng vì chỉ biết deadline mới sau khi callback kiểm tra state Rust.

Rust unit tests và Node N-API/adapter tests bao phủ atomic rejection, duplicate-key cancellation, generation ordering, một shared wakeup và callback đúng namespace. Đây là tối ưu batch và giảm ranh giới Node↔Rust, không xóa Node callback runtime; persistence/ranking và soak test vẫn là phần còn lại của Giai đoạn 1.


## Cập nhật 24-11-2026 — Rust quyết định deadline các giai đoạn của Nối Từ Solo

`NoituServiceStore` bổ sung operation `solo_turn_deadlines`. Rust xác minh session còn active, đúng mode Solo và đúng `soloTurnToken`, sau đó trả về danh sách stage `sleepy/afraid/expiry` cùng timestamp. Token cũ, session thiếu hoặc lượt chưa được khởi tạo bị từ chối; callback của lượt trước không thể tạo lại deadline cho lượt mới.

`src/application/games/services/noituService.js` expose cùng contract cho native và fallback. `plugins/commands/noitu.js` không còn tự quyết định ngưỡng 30/10 giây hoặc tính mốc 30/50/60 giây; plugin chỉ ánh xạ stage do Rust trả về sang reaction/timeout callback Zalo rồi gửi batch lên timer registry. Việc xác thực lượt hiện tại và retry khi đang xử lý vẫn chạy qua state machine Rust.

Rust unit test và Node parity test khóa stage ordering, timestamp, stale-token rejection và luồng callback tương thích. Đây là phần chuyển logic gameplay của Solo Bot khỏi plugin JS, không chỉ đổi scheduler.


## Cập nhật 24-11-2026 — Rust quyết định retry hay kết thúc lượt Solo

Operation `solo_expiry_decision` chuyển chính sách hết giờ vào `NoituServiceStore`: Rust kiểm tra token/session, thời gian còn lại và cờ processing rồi trả `retry` với thời điểm chờ kế tiếp hoặc `expire`. Khi đã hết giờ nhưng handler còn xử lý, Rust giữ lượt sống và trả retry 250 ms; khi đã hết giờ và không còn xử lý, Rust mới cho phép kết thúc. Token cũ hoặc session không còn active bị từ chối.

Plugin JS không còn tự so sánh `remainingMs`/`processing` để quyết định timeout; nó chỉ đặt lại timer theo `retryAfterMs` hoặc gọi callback gửi kết quả hết giờ. Rust và Node tests bao phủ còn thời gian, processing ở deadline, expire hợp lệ và stale token. Deadline planning và expiry decision của Solo Bot đều đã chuyển khỏi plugin.


## Cập nhật 24-11-2026 — gộp khởi tạo lượt Solo và stage planning thành một Rust call

Thêm operation `solo_start_turn`: Rust tăng generation/token, ghi startedAt/endsAt và trả luôn `sleepy/afraid/expiry` stage deadlines trong cùng transition. Adapter `beginSoloTurnWithSchedule` áp dụng session mirror nhưng không gọi N-API lần thứ hai để tính stage. Plugin Solo dùng kết quả trả về trực tiếp. API cũ `beginSoloTurn/getSoloTurnDeadlines` vẫn được giữ cho caller tương thích.

Ở callback expiry, plugin chỉ kiểm tra identity của session/prompt trong JS rồi gọi `solo_expiry_decision`, vốn tự xác minh token trong Rust. Không còn gọi `checkSoloTurn` rồi lại gọi một N-API expiry check thứ hai cho cùng callback. Nhờ vậy mỗi lần expiry chỉ cần một lần state validation qua N-API.


## Cập nhật 24-11-2026 — Sâm previous-winner state chuyển hoàn toàn về Rust

Adapter `samRustAdapter.js` không còn giữ Map `previousWinners` hoặc tự cập nhật winner sau từng thao tác. Tất cả đường kết thúc ván (đánh hết bài, báo Sâm/thắng trắng, timeout, rời bàn/forfeit và finish tường minh) tiếp tục ghi winner vào `SamServiceStore`; thao tác tạo phòng mới lấy previous winner trực tiếp từ Rust. `options.previousWinnerUid` vẫn được chấp nhận như override tường minh từ caller, không còn là nguồn mirror nội bộ.

Rust restore cũng khôi phục previous winner từ phòng đã kết thúc (ưu tiên `winnerUid`, fallback `settlement.winnerUid`). Vì vậy sau process restart, khi snapshot phòng finished được nạp lại, round kế tiếp vẫn chọn người thắng trước làm người đi đầu mà không cần Map của Node. Bổ sung Rust regression test mô phỏng store cũ → serialize → store Rust mới → restore → create/start round kế tiếp; kiểm tra first-player thực tế.


## Cập nhật 24-11-2026 — bỏ Map timer trùng trong command Nối Từ

Xóa `soloTurnTimers`, `quickNoituTimers` và `ghepChuTimers` khỏi `plugins/commands/noitu.js`. Các Map này chỉ lưu virtual handle mà `gameTimerScheduler.timers` đã quản lý; chúng không còn là nguồn chống stale callback. Adapter timer tự so khớp generation khi deadline được lấy khỏi Rust, và service Rust tiếp tục kiểm tra session/deadline/token trước khi hết hạn. Plugin chỉ giữ callback side-effect Zalo và yêu cầu scheduler schedule/cancel.

Diagnostics `solo/quick/ghepchu` nay đếm trực tiếp key trong scheduler registry thay vì shadow Map. Regression test Nối Từ Tốc Độ lấy handle từ scheduler và xác nhận handle cũ đã được cleared, handle mới còn hiệu lực sau khi callback cũ được gọi thử.


## Cập nhật 24-11-2026 — Nối Từ leaderboard projection/sort chuyển sang Rust

Thêm `native/game-core-rs/src/noitu_ranking.rs` và operation `leaderboard` trong `NoituServiceStore`. Rust nhận snapshot các User rows sau khi JavaScript đọc DB, tự chọn điểm tổng/per-mode/per-month, chuẩn hóa số âm/NaN, fallback tên hiển thị, lọc UID và điểm dương, sắp xếp theo điểm rồi số lượt, giữ thứ tự DB ổn định khi hòa và giới hạn top 10. Adapter `noituService.rankLeaderboard` nối command tới Rust; đường JS hiện tại vẫn được giữ làm fallback nếu addon tắt hoặc operation lỗi.

Không thay schema User, không tạo kho ranking phụ và không di chuyển I/O DB sang một nơi khác. Phần đang chuyển là phép tính/xếp hạng trên snapshot; User store hiện hữu vẫn là nguồn dữ liệu bền vững. Rust unit tests bao phủ mode/month, tie-break, dữ liệu số dạng string, profile thiếu, điểm âm/NaN và giới hạn 10 kết quả.


## Cập nhật 24-11-2026 — Rust tính toán reset điểm Nối Từ

Mở rộng `noitu_ranking.rs` bằng pure transformation `reset_profile(data, mode)`. Rust tạo hồ sơ mới cho mode reset: trừ đúng điểm mode khỏi tổng và từng tháng, đặt mode về 0, giữ nguyên các mode khác; reset `solo` cũng reset `botWins`; reset `all` chỉ bỏ khóa `noitu`, không ảnh hưởng các trường User khác. Profile thiếu/không hợp lệ trả `changed=false`.

Command tiếp tục gọi `Users.getAll/getData/setData` và giữ nguyên schema JSON/Supabase hiện tại. Chỉ phép tính biến đổi profile chuyển sang Rust thông qua `NoituServiceStore.reset_profile`; nếu addon không có hoặc lỗi, logic JS cũ chạy làm fallback. Rust tests kiểm tra reset theo mode/tháng, solo botWins, all reset và profile thiếu.


## Cập nhật 24-11-2026 — Rust tính toán cộng điểm Nối Từ

Thêm operation `add_score` trong `noitu_ranking.rs`. Rust tạo profile mới, cập nhật điểm tổng, số lượt, số trận thắng Solo, điểm theo mode và tổng điểm mode trong khóa tháng được truyền vào. Không tự lấy giờ trong Rust; ứng dụng vẫn xác định month key theo múi giờ hiện hành để giữ cùng kỳ thống kê. Hàm Rust không mutate input snapshot.

`updateNoituScore` vẫn đọc User record, gọi `Users.setData` đúng một lần và giữ nguyên schema; phép tính profile chuyển sang Rust qua `NoituServiceStore.add_score`. Khi native addon chưa có hoặc lỗi, code JS trước đó làm fallback. Regression kiểm tra cộng điểm nhiều mode, moves, botWins, total/month aggregates và không ghi đè các mode cũ.


## Cập nhật 24-11-2026 — đồng bộ room index theo response, không quét toàn bộ sau mỗi thao tác

Native `noituRoomService.execute()` trước đây gọi operation `list` sau mọi lệnh `create/join/start/play/pass/leave/get/finish/stop`, khiến mỗi nước đi lại serialize danh sách toàn bộ phòng Rust sang JS dù caller chỉ tác động một group. Nay chỉ giữ một lần `list` khi service khởi tạo; các thao tác thường trích snapshot `room` trong response để cập nhật đúng khóa `rooms` và `groupRooms`, hoặc xóa đúng group khi phòng kết thúc/rời trống. Đường `list` tường minh vẫn hỗ trợ full refresh.

Giữ nguyên API `rooms/groupRooms`, object hydration Map/Set và response của service. Regression test đếm số lần gọi `list`: create/join/start/play/finish không phát sinh lần quét bổ sung, đồng thời indexes vẫn phản ánh đúng trạng thái waiting/active/finished. Đây là giảm một Rust N-API call và full-state serialization cho mỗi thao tác phòng Nối Từ.


## Cập nhật 24-11-2026 — Caro bỏ JS session Map trong nhánh native

Nhánh native của `caroService.js` không còn giữ `sessions: Map`, không còn `cacheSession/syncSessionResult` và không quét `list` lúc khởi động. `CaroServiceStore` là nguồn session duy nhất; `get/has/set/delete/clear/values/keys/entries/forEach/size` được giữ qua một Map-compatible facade gọi trực tiếp các operation Rust `get/import/finish/clear/list`. Nhánh fallback khi addon tắt vẫn dùng Map JS như trước.

Thêm Rust regression cho import/get/list/delete/clear và Node regression xác nhận native branch không phải Map nhưng API cũ `sessions.get/has` vẫn đọc đúng trạng thái, các thao tác start/join/move/finish không gọi `list` toàn bộ. Điều này xóa một bản copy session và bỏ lần full session serialization lúc bot khởi tạo.


## Cập nhật 24-11-2026 — bỏ N-API replace lặp lại cho snapshot Sâm/Tiến Lên

Adapter Sâm và Tiến Lên fingerprint wire snapshot cuối cùng đã được Rust xác nhận bằng `WeakMap` theo object room. `snapshot()/syncRoom()` chỉ gọi `replace` khi dữ liệu room thực sự thay đổi; các lời gọi lặp không còn JSON serialize, lock và ghi cùng một trạng thái vào Rust. Khi caller cũ thay đổi trực tiếp player, Set `passed`, metadata hoặc nested state, fingerprint sẽ khác và adapter vẫn gửi bản cập nhật cho Rust một lần.

Không thay đổi public API, object identity, Map/Set tương thích hoặc state machine Rust. Regression tests đếm `replace`: hai snapshot liên tiếp không đổi bằng 0 lần ghi; sửa trực tiếp player rồi snapshot cần đúng 1 lần ghi, snapshot tiếp theo lại thành no-op.


## Cập nhật 24-11-2026 — bật Rust game timer background worker mặc định

`src/app/startBot.js` gọi `enableRustGameTimerRuntime()` trước khi nạp command/event. Khi không có biến override, `JT_RUST_GAME_TIMER_RUNTIME` được đặt thành `1`, vì vậy shared game deadline registry dispatch bằng thread Rust + N-API ThreadsafeFunction thay vì giữ một Node timeout làm wakeup. Có thể rollback vận hành bằng `JT_RUST_GAME_TIMER_RUNTIME=0`; `JT_RUST_GAME_TIMERS=0` tắt toàn bộ native timer scheduler. Nếu native addon không load, adapter vẫn rơi về Node timer để không treo game.

Node regression kiểm tra default-on và hai opt-out. Integration regression hiện có vẫn kiểm tra Rust worker dispatch, dừng/restart worker, không giữ Node event loop và shared namespace callbacks. Chưa coi đây là soak test production; cần theo dõi timer drift và shutdown trên Termux/ARM64.


## Cập nhật 24-11-2026 — chuyển điểm Nối Từ Classic event sang cùng Rust score operation

`plugins/events/noitu.js` nay gọi `game.addScoreToProfile` với `mode=classic`, `move=true` và month key tính ở UTC+7, giống contract score của command. Rust tính total/mode/month/moves; event chỉ còn đọc User record và ghi lại bằng `Users.setData`. Khi native addon không có hoặc call lỗi, logic JS cũ vẫn là fallback. Nhờ vậy cả hai luồng command và event không còn hai bản score arithmetic riêng.


## Cập nhật 24-11-2026 — Rust config-core cho validation và redaction

`domain-core-rs` bổ sung `configValidateJson/configRedactJson`: Rust kiểm tra các rule config hiện hành theo đúng thứ tự thông báo lỗi và che key/secret/token/password/cookie/IMEI/credential, query-string secret và Bearer token. Redaction giữ tương thích với hành vi cũ đối với mảng (chỉ mask string trực tiếp trong mảng; object bên trong mảng được giữ nguyên).

`core/config/index.js` dùng Rust cho cây dữ liệu JSON-safe; giá trị đặc biệt, object có prototype riêng, circular reference hoặc khi `JT_RUST_CONFIG_CORE=0` vẫn dùng JS fallback. YAML file I/O, loadDotEnv, mergeDefaults, thứ tự ENV override, deepFreeze và việc đổi admin/support IDs sang string vẫn ở Node để giữ nguyên startup contract. Rust không nhận hay log giá trị secret qua diagnostics.


## Cập nhật 24-11-2026 — bỏ get trước các mutation Ghép Chữ

Rust `GhepchuServiceStore` tự kiểm tra session, player, status và sessionToken trong `begin_submit/begin_skip/finish/stop`. Adapter nay dùng snapshot đã cache làm target giữ object identity; response mới từ Rust là nguồn quyết định. `submit/skip/finish/stop` không còn gọi `get` trước mutation. `updatePlayerProfile/setReplyPending` dùng cache trước và chỉ đọc Rust khi cache chưa có.

Regression test đo operation `get` trong chuỗi update profile, reply pending, submit, skip, finish và stop: với session vừa tạo/cached, số lần pre-read bằng 0. Rust vẫn xác minh token/trạng thái; JS chỉ giữ Map-compatible object để các trường phụ do command layer gắn vào không bị mất.


## Cập nhật 24-11-2026 — Ghép Chữ đọc session từ cache trước

`ghepchuRustAdapter.get(threadId)` nay trả về đúng object đã được đồng bộ trong Map-compatible cache; chỉ gọi Rust khi cache miss hoặc truyền `{ refresh: true }`. Vì toàn bộ state transition production đi qua adapter và `applySession` cập nhật cache sau response Rust, các lần đọc liên tiếp không cần thêm N-API/JSON deserialize. Các thuộc tính tương thích mà plugin cũ gắn trực tiếp lên session (ví dụ `replyPending`) cũng không bị ghi đè chỉ vì một lệnh get.

Regression test xác nhận repeated get dùng cùng object, giữ local compatibility flags và hot lifecycle vẫn không gọi operation Rust `get`.


## Cập nhật 24-11-2026 — Nối Từ phòng đọc compatibility index trước N-API

Sau khi bỏ full `list` sau mỗi mutation, `NoituRoomService.get(threadId)` nay dùng `groupRooms -> rooms` index đã được cập nhật từ response Rust. Cache miss vẫn query Rust và cập nhật lại index; callers cần xác minh state bằng Rust có thể gọi `get(threadId, { refresh: true })`. `create/join/start/play/pass/leave/finish/stop/list` tiếp tục cập nhật hoặc refresh index ở đúng operation.

Regression test đếm N-API `get`: hai lần đọc sau create không phát sinh call; một lần explicit refresh tạo đúng một call, các lần đọc sau lại dùng cache. Cùng với `46d9eef`, đường đọc/ghi của Nối Từ phòng không còn quét list hoặc đọc Rust lặp lại khi index đã đồng bộ.


## Cập nhật 24-11-2026 — Caro trả boolean guard trực tiếp từ Rust

`CaroServiceStore` bổ sung hai operation `is_busy` và `is_playing`. Native facade không còn gọi `get` và chuyển toàn bộ session JSON sang JS chỉ để kiểm tra trạng thái; Rust đọc status trong store và trả boolean trực tiếp. Logic giữ nguyên: waiting/active đều busy, chỉ active là playing, missing/ended trả false.

Rust unit test khóa các trạng thái missing, waiting, active và ended. Node regression test đếm operation N-API và xác nhận guard chỉ gọi `is_busy/is_playing`, không gọi `get`. Đây là giảm serialization trên đường kiểm tra trước khi xử lý lệnh Caro.


## Cập nhật 24-11-2026 — Tiến Lên bỏ N-API round-trip thứ hai trong busy guard

`tlmnRustAdapter.isBusy()` vẫn gọi `syncRoom()` trước để bảo đảm mutation trực tiếp từ các caller legacy được ghi về Rust. Sau khi sync, kết quả `room.status !== "finished"` chính là cùng rule `room_busy` trong Rust; không cần thêm một operation `is_busy` chỉ để đọc lại boolean. Khi room không đổi, fingerprint làm `syncRoom` no-op và toàn bộ guard chỉ dùng cache. Khi room bị caller sửa trực tiếp, adapter gửi đúng một `replace` rồi đánh giá snapshot vừa đồng bộ.

Regression test đếm operation: cache sạch có 0 lần `get/replace/is_busy`; mutation legacy có đúng một `replace`, không gọi `is_busy`.


## Cập nhật 25-11-2026 — bỏ Caro N-API probe trên event Nối Từ idle

`plugins/events/noitu.js` trước đây gọi `caro.isPlaying(threadId)` trước khi kiểm tra session Nối Từ. Vì handler nhận mọi tin nhắn thường trong nhóm, điều này tạo một Rust/N-API call không cần thiết cho cả nhóm không chơi Nối Từ. Nay kiểm tra `game.get(threadId)` từ session cache trước; chỉ khi có session và đúng người đang tới lượt mới hỏi Caro để giữ nguyên ưu tiên của Caro.

Regression test giả lập nhóm không có session và xác nhận `caro.isPlaying` không bị gọi. Test hiện có vẫn khóa trường hợp Caro đang active thì không chiếm input của Nối Từ. Thay đổi này giảm native call trên đường event idle, không đổi rule phân quyền/lượt hoặc message response.


## Cập nhật 25-11-2026 — Caro lọc cú pháp nước đi trước khi đọc session Rust

`plugins/commands/caro.js` trước đây gọi `game.get(threadId)` cho mọi tin nhắn văn bản không phải lệnh trong nhóm, rồi mới kiểm tra nội dung có phải số ô 001–256 hay không. Nay parse cú pháp ô trước và chỉ đọc session Rust khi tin nhắn thực sự có dạng một nước đi; các tin nhắn chat thông thường thoát mà không phát sinh N-API/JSON serialization. `join caro`, `lose/leave/stop` và luồng chọn chế độ 1/2 vẫn giữ nguyên thứ tự xử lý.

Regression test theo dõi số lần gọi `game.get` và khóa kỳ vọng bằng 0 cho tin nhắn văn bản thông thường. Các test hiện có tiếp tục bao phủ structured payload, malformed UID, lệnh điều khiển và lựa chọn chế độ.


## Cập nhật 25-11-2026 — Caro bỏ hàng đợi nhóm cho chat không liên quan

Ngoài việc bỏ Rust session lookup cho văn bản thường, `plugins/commands/caro.js` nay có `shouldQueueIncoming` kiểm tra payload, prefix, self-message, cú pháp ô bàn cờ và các lệnh điều khiển trước khi lấy per-thread FIFO lock. Tin nhắn chat không liên quan không đi vào hàng đợi Caro. Các input có thể là nước đi/chọn mode và `join caro/lose/leave/stop` vẫn đi qua FIFO như trước để giữ thứ tự thao tác trong cùng nhóm.

Regression test khóa cả fast filter lẫn danh sách input vẫn phải vào queue. Đây là giảm queue contention trên nhóm đông chat; không đổi thứ tự xử lý của thao tác game hợp lệ.


## Cập nhật 25-11-2026 — loại bỏ bản tính điểm/xếp hạng Nối Từ trùng trong JavaScript

Các service Rust đã sở hữu `add_score`, `leaderboard` và `reset_profile`; tuy nhiên command và Classic event vẫn giữ phép tính JavaScript dự phòng khi N-API lỗi. Các nhánh tính điểm, sắp xếp BXH và reset profile trùng đã được gỡ. Node chỉ đọc User record, gửi snapshot sang Rust rồi ghi lại kết quả Rust trả về. Nếu Rust operation lỗi hoặc trả payload không hợp lệ, thao tác thất bại an toàn và không ghi một profile tự tính bằng JavaScript. Riêng event Classic vẫn gửi thông báo nước đi hợp lệ, đồng thời báo điểm chưa đồng bộ nếu ghi điểm thất bại.

Adapter `noituService.update` cũng đổi sang gửi candidate snapshot sang Rust trước; chỉ sau khi nhận lại session hợp lệ mới cập nhật object mirror hiện tại. Lỗi N-API/response không còn làm cache JavaScript lệch khỏi state Rust. Thêm regression tests cho score/rank/reset Rust failure và lỗi replace. Canvas/card, nội dung phản hồi Zalo, User storage schema và I/O DB không đổi.


## Cập nhật 25-11-2026 — Rust xác thực và kết thúc vòng đời Nối Từ Solo

Thêm operation `solo_finish` vào `NoituServiceStore`. Rust xác minh session còn active và đúng mode Solo, kiểm tra outcome hợp lệ, token lượt hiện tại, deadline hết hạn, cờ processing và ngưỡng số lần sai trước khi chuyển session sang `stopped`, ghi `soloFinished/soloOutcome/soloFinishedAt`, lấy điểm người chơi và loại session khỏi store trong cùng một transition. Các outcome được phân loại rõ: timeout, loss, forfeit, stop, ai_win, ai_error và aborted. Timeout không thể kết thúc sớm, callback cũ hoặc lượt đang xử lý không thể đóng nhầm session; loss không thể được xác nhận trước khi đủ số lần sai.

Adapter `noituService.finishSolo` chỉ áp dụng snapshot đã được Rust commit rồi xóa compatibility cache. Plugin không còn tự đặt `soloFinished` hoặc tự quyết định điều kiện thắng/thua; các nhánh timeout, ba lần sai, chịu thua, dừng/rời ván, AI không có đáp án, AI play lỗi và khởi tạo không có nghĩa đều gọi transition Rust. Node tiếp tục giữ timer callback, thu hồi prompt, mention, gửi tin Zalo và cập nhật User store.

Bổ sung Rust unit tests và Node parity tests cho premature loss, stale token, timeout sớm, processing, session removal và các đường kết thúc. Không đổi card/canvas, thông báo, mention hoặc schema dữ liệu.
