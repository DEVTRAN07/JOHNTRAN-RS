// Vòng listen — tách từ main.rs cũ sang file riêng theo sơ đồ §3.2.
// (Giữ nguyên logic cũ, chỉ dời code; chưa thêm ghi jt-cache / topchat /
// schedulePanelIncomingRecord — các hook đó là phase sau.)
//   1. Mở WebSocket listen, nhận ListenerEvent.
//   2. Dedup theo cliMsgId (giữ tối đa 1000 id gần nhất).
//   3. Replay old_messages: chỉ log, không thực thi lại lệnh cũ
//      (bản cũ cũng chỉ log; lọc theo timestamp là phase sau).
//   4. Watchdog: nếu quá 30 phút không có event thì cảnh báo
//      (nhóm im lặng là bình thường, chỉ để phát hiện half-open).
//      Sơ đồ ghi watchdog 30s — bản cũ dùng 30 phút vì nhóm im lặng
//      là bình thường; giữ 30 phút như cũ, phase sau cân nhắc lại.
//   5. Mất kết nối → reconnect 5s → 60s (chưa cộng jitter 15% như sơ đồ;
//      phase sau bổ sung); 3 lần fail liên tiếp → thoát mã 2 (main exit 2).
//   6. Mọi tin đến: router xử lý lệnh → gửi lại qua jt-zalo.
//   7. Nhóm mặc định TẮT bot: chỉ nhóm nào đã `/bot on` mới xử lý lệnh
//      — cờ này chưa có trong ThreadData nên chưa kiểm tra ở đây (phase sau).

use jt_router::{Reply, Router};
use jt_zalo::{parse_message_event, ZaloBot, ZaloEvent as ListenerEvent};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::signal::unix::{signal, SignalKind};

/// Chạy vòng listen cho tới khi cần thoát (SIGINT/SIGTERM hoặc
/// 3 lần fail liên tiếp). Caller (main) dọn dẹp rồi exit(2) như cũ.
pub async fn serve(bot: Arc<ZaloBot>, router: Arc<Router>) {
    let cfg = router.config.clone();
    let mut consecutive_failures = 0u32;
    let mut last_event = Instant::now();
    let mut processed: HashSet<String> = HashSet::new();

    'outer: loop {
        let mut rx = match bot.listen().await {
            Ok(rx) => {
                consecutive_failures = 0;
                rx
            }
            Err(e) => {
                consecutive_failures += 1;
                println!("[listen] mở WebSocket thất bại lần {consecutive_failures}: {e}");
                if consecutive_failures >= 3 {
                    println!("[listen] Thất bại 3 lần liên tiếp, thoát để supervisor restart");
                    break 'outer;
                }
                let delay = std::cmp::min(5000u64 * consecutive_failures as u64, 60000);
                tokio::time::sleep(Duration::from_millis(delay)).await;
                continue 'outer;
            }
        };
        println!("[listen] Đang lắng nghe tin nhắn...");
        loop {
            tokio::select! {
                _ = async {
                    signal(SignalKind::interrupt()).expect("SIGINT handler").recv().await;
                } => {
                    println!("[rust] Nhận SIGINT, đang dừng...");
                    break 'outer;
                }
                _ = async {
                    signal(SignalKind::terminate()).expect("SIGTERM handler").recv().await;
                } => {
                    println!("[rust] Nhận SIGTERM, đang dừng...");
                    break 'outer;
                }
                event = rx.recv() => {
                    let Some(event) = event else {
                        println!("[listen] WebSocket đóng, kết nối lại...");
                        break;
                    };
                    // Watchdog: nếu đã quá 30 phút không có event thì cảnh báo
                    // (nhóm im lặng là bình thường, chỉ để phát hiện half-open).
                    if last_event.elapsed() > Duration::from_secs(1800) {
                        println!("[listen] Cảnh báo: 30 phút không có event mới (có thể half-open)");
                    }
                    last_event = Instant::now();
                    match &event {
                        ListenerEvent::Connected => println!("[listen] WebSocket connected"),
                        ListenerEvent::Disconnected { code, reason } => {
                            println!("[listen] WebSocket disconnected {code}: {reason}");
                            break;
                        }
                        ListenerEvent::Error(msg) => {
                            println!("[listen] Lỗi: {msg}");
                        }
                        ListenerEvent::Message(_) | ListenerEvent::GroupMessage(_) => {
                            if let Some((thread_id, uid_from, text, is_group, cli_msg_id)) =
                                parse_message_event(&event)
                            {
                                // Dedup cliMsgId như JS cũ.
                                if let Some(id) = cli_msg_id.clone() {
                                    if processed.contains(&id) {
                                        continue;
                                    }
                                    processed.insert(id);
                                    if processed.len() > 1000 {
                                        if let Some(first) = processed.iter().next().cloned() {
                                            processed.remove(&first);
                                        }
                                    }
                                }
                                // Bỏ qua chat riêng nếu tắt.
                                if !is_group && !cfg.allow_private_command {
                                    continue;
                                }
                                // Tin self chỉ chạy khi bật allow_self_command.
                                let is_self = uid_from == bot.uid;
                                if is_self && !cfg.allow_self_command {
                                    continue;
                                }
                                let text_trim = text.trim().to_string();
                                if text_trim.is_empty() {
                                    continue;
                                }
                                // 1) Lệnh có prefix.
                                let prefix = cfg.prefix.clone();
                                let reply = if text_trim.starts_with(&prefix) {
                                    router.handle_command(&thread_id, is_group, &uid_from, &text_trim).await
                                } else {
                                    // 2) Điều hướng trần: số / next / prev / out cho nhạc đang chờ.
                                    router.handle_nav(&thread_id, &text_trim).await
                                };
                                match reply {
                                    Reply::None => {}
                                    Reply::Text(msg) => {
                                        if let Err(e) = bot.send_message(&thread_id, &msg, is_group).await {
                                            println!("[send] lỗi: {e}");
                                        }
                                    }
                                    Reply::Attachment { text, file } => {
                                        if !text.is_empty() {
                                            let _ = bot.send_message(&thread_id, &text, is_group).await;
                                        }
                                        let path = file.to_string_lossy().to_string();
                                        if let Err(e) = bot.send_attachment(&thread_id, &path, is_group).await {
                                            println!("[send] gửi file lỗi: {e}");
                                        }
                                    }
                                }
                            }
                        }
                        ListenerEvent::OldMessages(v) => {
                            // Backfill: chỉ log, không thực thi lại lệnh cũ.
                            println!("[listen] old_messages: {}", v.to_string().chars().take(200).collect::<String>());
                        }
                        _ => {}
                    }
                }
            }
        }
        // Rớt khỏi vòng listen trong -> reconnect sau delay.
        consecutive_failures += 1;
        if consecutive_failures >= 3 {
            println!("[listen] Thất bại 3 lần liên tiếp, thoát để supervisor restart");
            break 'outer;
        }
        let delay = std::cmp::min(5000u64 * consecutive_failures as u64, 60000);
        println!("[listen] Kết nối lại sau {delay}ms...");
        tokio::time::sleep(Duration::from_millis(delay)).await;
    }
}
