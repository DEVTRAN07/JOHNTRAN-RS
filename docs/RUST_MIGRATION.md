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

**Trạng thái cập nhật 22-11-2026:** migration đã tiếp tục qua nhiều game service và adapter; các commit mới nhất đưa state machine Ghép Chữ vào Rust và giữ tương thích với các cờ runtime đang được command Zalo sử dụng. CI run 44984706187 trên commit a0582e0 hoàn tất **success**, gồm Rust build/test, các smoke test Caro/Nối Từ/Sâm/Tiến Lên/Ghép Chữ, toàn bộ Node test suite, test command, test tổng thể và benchmark. Bot vẫn đang chạy qua Node.js + N-API trong giai đoạn chuyển tiếp; chưa phải bot thuần Rust.

**Phạm vi đang làm:** Giai đoạn 1/8 — Game Services. Ghép Chữ đã đưa UUID token phiên, reserve/activate state machine, expiry deadline/ticket và quyết định kết thúc ván sang Rust; Rust chặn callback sớm/cũ và không kết thúc khi processing/replyPending; Node chỉ giữ setTimeout, gửi card và side-effect Zalo. Chuẩn hóa cụm từ/đáp án, tạo ô chữ, entropy hệ điều hành cho xáo chữ/chọn từ/chọn prefix, lọc và dựng puzzle cũng ở Rust; JavaScript vẫn giữ HTTP/cache từ điển. Caro đã chuyển deadline, timeout ticket, generation/token và kiểm tra hết hạn lượt/phòng chờ sang Rust; Node chỉ còn gọi setTimeout và thực thi callback/side-effect Zalo. Sâm đã chuyển parser nước đi dạng text, tạo mã phòng 5 số, UUID game token, chia bài, chọn người đi đầu, phát hiện/so sánh Sâm trắng và khởi tạo ván vào Rust; adapter chỉ truyền input thô/mã/token do caller chỉ định; mặc định Rust lấy entropy hệ điều hành, random injection chỉ phục vụ test/parity. Sâm đã chuyển deadline, timeout ticket và kiểm tra hết hạn lượt/phòng chờ vào Rust, đồng thời vẫn giữ roomId/gameToken/turnVersion/playedCount để chặn callback cũ; Node chỉ phát setTimeout và thực hiện callback/side-effect Zalo. Tiến Lên đã chuyển parser cú pháp đánh bài, tạo mã phòng 5 số, UUID game token, xáo/chia bài, chọn người mở màn và chia tay bài practice cố định vào Rust; adapter chỉ truyền mã/token khi caller tự chỉ định; mặc định Rust lấy entropy hệ điều hành, random injection chỉ dành cho test/parity. Bộ chọn nước đi AI thường và nhanh cũng đã chuyển vét tổ hợp, xác thực luật, điều kiện sau bỏ lượt và chấm điểm sang Rust; JS chỉ còn đường fallback tương thích. Rust cũng đã có state machine start, xét bài trắng, deadline/timeout ticket của lượt và phòng chờ theo turnVersion/gameToken/playedCount; Node chỉ giữ setTimeout và side-effect Zalo. Nối Từ Tốc Độ đã chuyển phép tính thời gian còn lại, expiry deadline, ticket token và thao tác kết thúc session theo deadline sang Rust; Node chỉ giữ setTimeout và gửi thông báo kết thúc. JavaScript vẫn giữ HTTP/cache của dịch vụ từ điển và lớp tương thích cho tới khi Rust HTTP client, timer/runtime và các game còn lại đạt parity. Không đánh dấu Giai đoạn 1 hoàn tất khi timer/game persistence vẫn phụ thuộc JS. Giai đoạn 2 đã chuyển schema JSON, pretty serialization của flushSync và snapshot/mutation/serialization/atomic flush của background writer sang Rust; Node Worker giữ queue, revision, debounce/retry/flush barrier cùng fallback JS cho giá trị không chuyển đổi được. JsonStore và Supabase giữ API tương thích. Cache LRU đã chuyển metadata TTL, LRU order, eviction, hit/miss, invalidate và prune sang Rust; JS giữ object payload và in-flight Promise để đảm bảo identity/API cũ. Nối Từ phòng đã chuyển sinh mã phòng ngẫu nhiên và kiểm tra trùng sang Rust; adapter JS chỉ truyền mã do người dùng chỉ định nếu có, còn fallback cũ vẫn được giữ cho môi trường chưa build addon. Việc chọn cụm từ mở đầu cho Nối Từ thường, Nối Từ Tốc Độ và Nối Từ phòng cũng đã chuyển vào Rust; entropy mặc định được lấy trong Rust, còn random injection tường minh chỉ phục vụ test/parity. Nối Từ Solo đã chuyển khởi tạo ván (người chơi, AI, từ mở màn và state), token thế hệ lượt, deadline, kiểm tra callback cũ, cờ processing và bộ đếm 3 lần sai vào Rust; Node chỉ giữ bộ hẹn giờ, tra từ điển/AI async và side-effect Zalo như reaction/thu hồi/gửi kết quả. AI Nối Từ đã chuyển kho từ mở màn, kho câu trả lời offline, bộ lọc từ đã dùng, chọn nước đi, tra nghĩa curated và lọc/deduplicate gợi ý từ điển sang Rust; Node chỉ giữ adapter HTTP/cache từ điển để lấy gợi ý động và thực hiện side-effect.

## 3. Các giai đoạn chuyển đổi

### Giai đoạn 0 — Khóa hợp đồng hành vi và nền tảng kiểm thử

- Kiểm kê toàn bộ command, event, service, storage schema, Zalo API đang dùng và các luồng đăng nhập.
- Lập fixture đầu vào/đầu ra cho message, event Zalo, lỗi, phân quyền, dữ liệu và media.
- Chuẩn hóa các hợp đồng Rust cho Message, Thread, User, Attachment, Mention, CommandContext, EventContext và kết quả gửi tin.
- Mỗi module có bảng: file JS hiện tại → module .rs thay thế → dữ liệu vào/ra → test parity → điều kiện xóa JS.
- Thiết lập benchmark baseline trước khi thay đổi.

**Hoàn tất khi:** có danh mục module và test hồi quy đủ để chứng minh không mất chức năng.

### Giai đoạn 1 — Hoàn thành domain và toàn bộ game service

Chuyển lần lượt các module còn lại, không gom tất cả vào một lần:

- Caro: kiểm tra lại Rust service mới, tương thích timer, kết quả thắng/hòa, timeout và dọn phòng.
- Nối Từ: hoàn tất service nhanh, service phòng, lượt chơi, điểm, lịch sử và các luồng event.
- Sâm và Tiến Lên: chuyển room/service state, chia bài, lượt, đánh bài, bỏ lượt, chặt, kết thúc, timeout và tính kết quả; không chỉ dừng ở luật lá bài.
- Ghép Chữ và các game còn lại: session, lobby, state transition, ranking và persistence.
- Chuẩn hóa một game runtime chung trong Rust cho vòng đời session, turn, timeout và cleanup.

Các timer sẽ do Rust async runtime đảm nhiệm khi game runtime Rust được đưa vào sử dụng; trong lúc chuyển tiếp có thể giữ timer adapter JS nhưng phải kiểm tra generation/version để timer cũ không kết thúc nhầm ván mới.

**Hoàn tất khi:** các game service Rust tự quản lý trạng thái; command/event không phải sửa Map/Set hay state JavaScript để hoàn tất một ván.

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

1. Xác nhận Caro service Rust mới trên CI và runtime sau khi build addon.
2. Chuyển Nối Từ service còn lại và toàn bộ Sâm/Tiến Lên state service.
3. Port các game/event còn lại rồi chuyển group/user/moderation state.
4. Làm storage/config/cache Rust.
5. Bắt đầu port Zalo login + WebSocket/API, kiểm tra protocol trên môi trường thử nghiệm.
6. Thay dispatcher/runtime và chuyển command/event từng file.
7. Port media/STK, supervisor/update/health/panel.
8. Cutover và gỡ Node.js sau khi đạt toàn bộ điều kiện.

**Không có bước tạo bot mới, không tạo nhánh Git và không bỏ chức năng đang có. Đích duy nhất là thay dần phần thực thi của JOHNTRAN hiện tại cho đến khi bot chạy thuần Rust.**
