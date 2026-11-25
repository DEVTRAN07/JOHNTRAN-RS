// Entry point thuần Rust — không spawn Node nữa.
//   config.yml -> login cookie, fail thì QR (tối đa 8 lần như JS cũ)
//   -> sync Supabase (best-effort) -> listen WebSocket qua zalo
//   -> router Rust xử lý lệnh -> gửi lại qua Zalo API.
// Health server mở trước login để Render/Koyeb thấy port ngay.
// Bridge binary (axum) vẫn được spawn nếu có, để phục vụ /render, /image, /media.
// Vòng listen/reconnect/watchdog/dedup/replay nằm ở listen.rs (sơ đồ §3.2).

mod health;
mod listen;
mod update_report;

use health::HealthState;
use config::Config;
use router::Router;
use store::Store;
use zalo::ZaloBot;
use std::path::PathBuf;
use std::process::exit;
use std::sync::Arc;
use std::time::Duration;

fn banner() {
    println!("╔══════════════════════════════════╗");
    println!("║  JOHN TRAN BOT  v1.2.0  (Rust)   ║");
    println!("╚══════════════════════════════════╝");
}

fn bridge_bin() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()))
        .unwrap_or_default()
        .join("bridge")
}

fn make_store() -> Arc<Store> {
    let supabase_url = std::env::var("SUPABASE_URL").unwrap_or_default();
    let supabase_key = std::env::var("SUPABASE_SERVICE_KEY")
        .or_else(|_| std::env::var("SUPABASE_ANON_KEY"))
        .unwrap_or_default();
    let force_json = std::env::var("JT_DB_DRIVER")
        .map(|v| v.to_lowercase() == "json")
        .unwrap_or(false)
        || std::env::var("SUPABASE_DISABLE")
            .map(|v| v.to_lowercase() == "true")
            .unwrap_or(false);
    if !force_json && !supabase_url.is_empty() && !supabase_key.is_empty() {
        println!("[db] Database: Supabase");
        return Arc::new(Store::new_supabase(&supabase_url, &supabase_key));
    }
    let db_file = std::env::var("JT_DB_FILE").unwrap_or_else(|_| "data/store.json".to_string());
    println!("[db] Database: JSON store ({db_file})");
    Arc::new(Store::new_json(&db_file))
}

async fn login_with_retry(cfg: &Config, health_state: &Arc<HealthState>) -> Result<ZaloBot, String> {
    // Thử cookie trước như JS cũ.
    let self_listen = cfg.zalo_client_config.self_listen;
    match ZaloBot::login_cookie(&cfg.account_file, self_listen).await {
        Ok(bot) => {
            println!("[zalo] Đã đăng nhập bằng cookie, uid={}", bot.uid);
            return Ok(bot);
        }
        Err(e) => {
            println!("[zalo] Login bằng cookie thất bại: {e}, chuyển sang QR...");
        }
    }
    if !cfg.login_qrcode {
        return Err("Cookie không hợp lệ và đăng nhập QR bị tắt".to_string());
    }
    // QR tối đa 8 lần, backoff 1s -> 15s như JS cũ.
    let mut attempts = 0;
    loop {
        attempts += 1;
        {
            let mut msg = health_state.login_message.write().await;
            *msg = "Đang chờ quét mã QR — mở /qr để xem".to_string();
        }
        match ZaloBot::login_qr(&cfg.user_agent, &cfg.account_file, Some(&cfg.qrcode_path), self_listen).await
        {
            Ok(bot) => {
                println!("[zalo] Đã đăng nhập bằng QR, uid={}", bot.uid);
                return Ok(bot);
            }
            Err(e) => {
                println!("[zalo] QR lần {attempts} thất bại: {e}");
                if attempts >= 8 {
                    return Err(format!("QR thất bại quá 8 lần: {e}"));
                }
                let delay = std::cmp::min(1000u64 * (1 << (attempts - 1)), 15000);
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
        }
    }
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();
    banner();

    let config_path = std::env::var("JT_CONFIG").unwrap_or_else(|_| "config.yml".to_string());
    let cfg = config::load(&config_path);
    println!("[config] prefix={} name={} admin={} support={}",
        cfg.prefix, cfg.name_bot, cfg.admin_bot.len(), cfg.support_bot.len());
    for (i, id) in cfg.admin_bot.iter().enumerate() {
        println!("[config]  ID ADMIN {}: {}", i + 1, if id.is_empty() { "Trống" } else { id });
    }

    // Health server trước login.
    let port: u16 = std::env::var("PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(8000);
    let health_state = HealthState::new(cfg.qrcode_path.clone());
    let health_handle = tokio::spawn(health::start(port, health_state.clone()));

    // Bridge (canvas/image/media) nếu có binary cùng thư mục.
    let mut bridge = if bridge_bin().exists() {
        match tokio::process::Command::new(bridge_bin()).spawn() {
            Ok(child) => {
                println!("[rust] bridge đã chạy");
                Some(child)
            }
            Err(e) => {
                println!("[rust] không chạy được bridge: {e}");
                None
            }
        }
    } else {
        None
    };

    let store = make_store();
    // Panel quản lý bot (crates/panel): chung cổng health ($PORT),
    // route /panel + /panel/api/*. Token lấy từ config.yml (panel.token).
    let panel_state = panel::PanelState::new(
        store.clone(),
        cfg.panel.token.clone(),
        cfg.name_bot.clone(),
        cfg.prefix.clone(),
        cfg.admin_bot.len(),
        cfg.support_bot.len(),
    );
    panel_state.push_log("[rust] Panel đã khởi động — mở /panel trên cổng health");
    health_state.set_panel(panel_state.clone()).await;
    // Supabase: đợi sync xong mới xử lý tin (best-effort, như JS cũ).
    if let Err(e) = store.sync().await {
        println!("[db] Chưa đồng bộ được database: {e} (vẫn chạy tiếp với mirror/cache)");
    }
    let router = Arc::new(Router::new(cfg.clone(), store.clone()));

    // Login (cookie -> QR).
    let bot = match login_with_retry(&cfg, &health_state).await {
        Ok(b) => b,
        Err(e) => {
            eprintln!("[zalo] Lỗi đăng nhập: {e}");
            let mut msg = health_state.login_message.write().await;
            *msg = format!("Đăng nhập thất bại: {e}");
            health_handle.abort();
            if let Some(mut b) = bridge.take() {
                let _ = b.kill().await;
            }
            exit(1);
        }
    };
    let bot = Arc::new(bot);
    // Gắn bot đã login vào router để các lệnh cần API Zalo (adduser,
    // /bot status, anti, spam, delmsg...) hoạt động; đồng thời cho
    // router biết đường dẫn config.yml (JT_CONFIG) để /reloadconfig
    // đọc đúng file.
    router.set_bot(bot.clone()).await;
    router.set_config_path(config_path).await;
    // Gắn bot vào panel (tra tên nhóm + gửi tin từ mục Zalo Chat).
    panel_state.set_bot(bot.clone());
    panel_state.set_logged_in(true);
    panel_state.push_log(&format!("[zalo] Đã đăng nhập, uid={}", bot.uid));
    health_state
        .logged_in
        .store(true, std::sync::atomic::Ordering::SeqCst);
    {
        let mut msg = health_state.login_message.write().await;
        *msg = "Đã đăng nhập, đang lắng nghe tin nhắn".to_string();
    }
    println!("[zalo] Đã đăng nhập thành công, uid={}", bot.uid);

    // Báo cáo kết quả /update từ lần chạy trước (nếu supervisor đã
    // ghi data/update-result.json): gửi về đúng nhóm rồi xóa file.
    // Best-effort — gửi lỗi thì chỉ log, không làm hỏng boot.
    // Gọi TRƯỚC listen::serve để báo cáo gửi ngay khi bot lên.
    let repo_dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    if let Some(report) = update_report::read_pending_update_report(&repo_dir, &cfg.name_bot) {
        if let Err(e) = bot
            .send_message(&report.thread_id, &report.text, report.thread_type == 1)
            .await
        {
            println!("[update] Không gửi được báo cáo cập nhật: {e}");
        }
    }

    // Vòng listen chính (tách sang listen.rs): tự reconnect như JS cũ
    // (delay 5s -> 60s, tối đa 3 lần fail liên tiếp thì thoát code 2
    // để supervisor restart). Trả về khi vòng listen kết thúc.
    // panel_state đi kèm để đếm tin/lệnh/lỗi + ghi log cho panel.
    listen::serve(bot, router, panel_state).await;

    health_handle.abort();
    if let Some(mut b) = bridge.take() {
        let _ = b.kill().await;
        let _ = b.wait().await;
    }
    println!("[rust] Shutdown complete");
    exit(2);
}
