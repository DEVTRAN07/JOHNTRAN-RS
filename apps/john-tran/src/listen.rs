// Vòng listen — tách từ main.rs cũ sang file riêng theo sơ đồ §3.2.
// (Giữ nguyên logic cũ, chỉ dời code; chưa thêm ghi cache /
// schedulePanelIncomingRecord — các hook đó là phase sau.
// Đếm topchat realtime ĐÃ móc vào đây: tin nhóm đã qua dedup tăng
// đếm trong bộ nhớ, flush gộp mỗi 2.5s — xem TopchatPending trong
// commands::metrics.)
//   1. Mở WebSocket listen, nhận ListenerEvent.
//   2. Dedup theo msgId; chỉ dùng cliMsgId khi thiếu ID máy chủ.
//   3. Replay old_messages: chỉ log, không thực thi lại lệnh cũ
//      (bản cũ cũng chỉ log; lọc theo timestamp là phase sau).
//   4. Watchdog: nếu quá 30 phút không có event thì cảnh báo
//      (nhóm im lặng là bình thường, chỉ để phát hiện half-open).
//      Sơ đồ ghi watchdog 30s — bản cũ dùng 30 phút vì nhóm im lặng
//      là bình thường; giữ 30 phút như cũ, phase sau cân nhắc lại.
//   5. Mất kết nối → reconnect 5s → 60s (chưa cộng jitter 15% như sơ đồ;
//      phase sau bổ sung); 3 lần fail liên tiếp → thoát mã 2 (main exit 2).
//   6. Mọi tin đến: router xử lý lệnh → gửi lại qua zalo.
//   7. Nhóm mặc định TẮT bot: chỉ nhóm nào đã `/bot on` mới xử lý lệnh
//      — cờ này chưa có trong ThreadData nên chưa kiểm tra ở đây (phase sau).

use commands::metrics::{merge_topchat_counts, TopchatPending};
use commands::syscmds::vietnam_date_key_now;
use commands::EventFields;
use router::{Reply, Router};
use zalo::{expand_group_messages, parse_message_event, ZaloBot, ZaloEvent as ListenerEvent};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::signal::unix::{signal, SignalKind};

#[derive(Clone, PartialEq, Eq, Hash)]
enum MessageId {
    Server(String),
    Client { sender: String, id: String, kind: String },
}

fn message_id(raw: &serde_json::Value, sender: &str, cli: Option<String>) -> Option<MessageId> {
    let data = raw.get("data").unwrap_or(raw);
    let server = data.get("msgId").and_then(|v| match v {
        serde_json::Value::String(s) if !s.is_empty() && s != "0" => Some(s.clone()),
        _ => v.as_u64().filter(|&n| n != 0).map(|n| n.to_string()),
    });
    server.map(MessageId::Server).or_else(|| {
        cli.filter(|s| !s.is_empty() && s != "0").map(|id| MessageId::Client {
            sender: sender.to_owned(),
            id,
            kind: data.get("msgType").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
        })
    })
}

fn is_self_message(raw: &serde_json::Value, sender: &str, bot: &str) -> bool {
    sender == bot || sender == "0"
        || [raw.get("isSelf"), raw.pointer("/data/isSelf")]
            .into_iter().flatten().any(|v| v.as_bool() == Some(true))
}

/// Chu kỳ flush đếm topchat (ms) — khớp JS `DEFAULT_FLUSH_DELAY_MS`
/// trong `plugins/events/topchatCounter.js` (2.5s, env
/// `JT_TOPCHAT_FLUSH_MS` ghi đè, kẹp 100–10000ms).
fn topchat_flush_ms() -> u64 {
    std::env::var("JT_TOPCHAT_FLUSH_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .map(|ms| ms.clamp(100, 10_000))
        .unwrap_or(2500)
}

/// Ghi đếm topchat đã drain vào ThreadStore (chạy trong task riêng để
/// không chặn vòng nhận event). Nhóm nào ghi lỗi thì trả đếm về
/// pending để flush lại kỳ sau (không mất đếm).
async fn flush_topchat_drained(
    router: &Arc<Router>,
    pending: &Arc<Mutex<TopchatPending>>,
    drained: Vec<(String, String, HashMap<String, u64>)>,
) {
    for (thread_id, date, counts) in drained {
        match router.thread_store.get_data(&thread_id).await {
            Ok(mut data) => {
                merge_topchat_counts(&mut data, &date, &counts);
                if let Err(e) = router.thread_store.set_data(&thread_id, &data).await {
                    println!(
                        "[topchat] ghi đếm nhóm {thread_id} lỗi: {e} — trả về pending để flush lại"
                    );
                    pending.lock().unwrap().requeue(&thread_id, &date, counts);
                }
            }
            Err(e) => {
                println!(
                    "[topchat] đọc dữ liệu nhóm {thread_id} lỗi: {e} — trả về pending để flush lại"
                );
                pending.lock().unwrap().requeue(&thread_id, &date, counts);
            }
        }
    }
}

/// Chạy vòng listen cho tới khi cần thoát (SIGINT/SIGTERM hoặc
/// 3 lần fail liên tiếp). Caller (main) dọn dẹp rồi exit(2) như cũ.
pub async fn serve(bot: Arc<ZaloBot>, router: Arc<Router>) {
    let cfg = router.config.clone();
    if router.load_observation_settings().await.is_err() {
        tracing::warn!("Không nạp được cấu hình quan sát Anti của các nhóm");
    }
    let audit_clock = Instant::now();
    let mut consecutive_failures = 0u32;
    let mut last_event = Instant::now();
    let mut processed = HashSet::new();
    let mut insertion_order = VecDeque::new();
    // Đếm topchat trong bộ nhớ (port phần "pending" của JS
    // topchatCounter): tin nhóm đã qua dedup chỉ cộng vào RAM, tick
    // dưới đây flush gộp vào ThreadStore — KHÔNG ghi store theo từng
    // tin (Json viết lại cả file, Supabase là 1 HTTP call) để khỏi
    // chặn đường trả lời. Sống qua reconnect (tạo 1 lần ở đây).
    let topchat_pending: Arc<Mutex<TopchatPending>> =
        Arc::new(Mutex::new(TopchatPending::new()));
    let mut flush_tick =
        tokio::time::interval(Duration::from_millis(topchat_flush_ms()));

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
                _ = flush_tick.tick() => {
                    // Flush đếm topchat: drain đếm chờ (nhanh, chỉ khóa
                    // RAM) rồi ghi store trong task riêng — không chặn
                    // vòng nhận event. Kỳ nào không có đếm chờ thì thôi.
                    let drained = topchat_pending.lock().unwrap().drain_all();
                    if !drained.is_empty() {
                        let router2 = router.clone();
                        let pending2 = topchat_pending.clone();
                        tokio::spawn(async move {
                            flush_topchat_drained(&router2, &pending2, drained).await;
                        });
                    }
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
                            for event in expand_group_messages(event, &bot.uid) {
                                let Some((thread_id, uid_from, text, is_group, cli_msg_id)) =
                                    parse_message_event(&event) else { continue };
                                let raw = match &event {
                                    ListenerEvent::Message(v) | ListenerEvent::GroupMessage(v) => v,
                                    _ => continue,
                                };
                                let is_self = is_self_message(raw, &uid_from, &bot.uid);
                                if is_self && !cfg.zalo_client_config.self_listen {
                                    continue;
                                }
                                if let Some(id) = message_id(raw, &uid_from, cli_msg_id) {
                                    let key = (is_group, thread_id.clone(), id);
                                    if !processed.insert(key.clone()) {
                                        continue;
                                    }
                                    insertion_order.push_back(key);
                                    if insertion_order.len() > 1000 {
                                        processed.remove(&insertion_order.pop_front().unwrap());
                                    }
                                }
                                // Đếm topchat (realtime): mỗi tin nhắn nhóm đã
                                // qua dedup tăng đếm cho người gửi — kể cả tin
                                // lệnh và tin của chính bot (như JS
                                // topchatCounter: "Count that account like any
                                // other member"). Chỉ tăng trong bộ nhớ
                                // (TopchatPending); tick flush dưới đây ghi
                                // gộp vào ThreadStore. Sang ngày mới:
                                // merge_topchat_counts reset bảng đếm khi ghi
                                // (rollover theo ngày giờ VN).
                                if is_group {
                                    let today = vietnam_date_key_now();
                                    topchat_pending.lock().unwrap().note_message(
                                        &thread_id,
                                        &uid_from,
                                        &today,
                                    );
                                }
                                if is_group {
                                    if let Some(rule) = router.observe_group_message(
                                        &thread_id, raw, &bot.uid, audit_clock.elapsed().as_millis() as u64,
                                    ).await {
                                        tracing::info!(target: "anti", mode = "observe", group = %thread_id, %rule, "Tin nhắn khớp quy tắc Anti");
                                    }
                                }
                                // Bỏ qua chat riêng nếu tắt.
                                if !is_group && !cfg.allow_private_command {
                                    continue;
                                }
                                // Tin self chỉ chạy khi bật allow_self_command.
                                if is_self && !cfg.allow_self_command {
                                    continue;
                                }
                                let text_trim = text.trim().to_string();
                                if text_trim.is_empty() {
                                    continue;
                                }
                                // Rút mentions / quote / quoted_uid 1 lần từ
                                // event thô (parseQuote + extractMentions của
                                // JS: commands::parse_event_fields).
                                let event_fields: EventFields = commands::parse_event_fields(raw, &text);
                                // 1) Lệnh có prefix.
                                let prefix = cfg.prefix.clone();
                                let reply = if text_trim.starts_with(&prefix) {
                                    router.handle_command(&thread_id, is_group, &uid_from, &text_trim, &event_fields).await
                                } else {
                                    // 2) Tin nhắn thường: điều hướng nhạc (số / next / prev /
                                    // out) rồi nước đi game (Caro/Nối Từ/Sâm/Tiến Lên) khi
                                    // đang có ván active — xem Router::handle_plain_message.
                                    router.handle_plain_message(&thread_id, is_group, &uid_from, &text_trim, &event_fields).await
                                };
                                // NOTE (voice): Reply hiện chỉ có Text /
                                // Attachment / None. Khi router worker thêm
                                // Reply::Voice (map từ CmdReply::Voice) thì
                                // thêm arm gọi bot.send_voice — cần
                                // ZaloBot::send_voice ở zalo (phase sau,
                                // JS gửi voice qua api.sendVoice với voiceUrl
                                // đã upload; tạm thời router map Voice →
                                // Attachment như /noi).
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn caption_and_photo_can_share_client_id_but_replays_match() {
        let key = |msg, kind| {
            message_id(&json!({"data":{"msgId":msg, "msgType":kind}}), "user", Some("1".into()))
        };
        assert!(key(42, "text") != key(43, "photo"));
        assert!(key(43, "photo") == key(43, "photo"));
        assert!(key(0, "text") != key(0, "photo"));
    }

    #[test]
    fn self_filter_distinguishes_senders_within_same_batch() {
        let batch = ListenerEvent::GroupMessage(json!({"data": {"groupMsgs": [
            {"idTo":"group", "uidFrom":"0"}, {"idTo":"group", "uidFrom":"user"}
        ]}}));
        let senders: Vec<_> = expand_group_messages(batch, "bot").into_iter().filter_map(|e| {
            let (_, sender, _, _, _) = parse_message_event(&e)?;
            let ListenerEvent::GroupMessage(raw) = e else { return None };
            (!is_self_message(&raw, &sender, "bot")).then_some(sender)
        }).collect();
        assert_eq!(senders, ["user"]);
    }
}
