// Login Zalo — tách từ wrapper zalo-rs cũ sang file riêng theo sơ đồ §3.1:
//   1. Đọc account.json + cookie.json (nếu có) → login bằng cookie.
//   2. Cookie fail → login QR, tối đa 8 lần do caller retry (backoff ở main).
//      QR base64 → lưu qr.png + phục vụ qua /qr của health server.
//      Lấy imei bằng generate_zalo_uuid (upstream đánh deprecated vì ưu tiên
//      IMEI thật từ browser, nhưng sau QR login không có IMEI thật —
//      đây là cách duy nhất).
//   3. Login thành công → lưu lại account.json + cookie.json.
//   4. Định dạng file như bot JS cũ:
//        account.json = { "imei": "...", "userAgent": "...", "cookie": "cookie.json" }
//        cookie.json  = [ { "name": "...", "value": "...", "domain": "...", ... }, ... ]

use super::client::ZaloBot;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use zalo_rs::api::login_qr::{login_qr, LoginQrEvent, LoginQrOptions};
use zalo_rs::context::{create_context, Credentials, Options, ZaloCookie};
#[allow(deprecated)]
use zalo_rs::crypto::generate_zalo_uuid;
use zalo_rs::http::init_http;
use zalo_rs::ZaloClient;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoginResult {
    pub uid: String,
    pub imei: String,
    pub user_agent: String,
}

fn parse_cookies(value: &serde_json::Value) -> Result<Vec<ZaloCookie>, String> {
    serde_json::from_value(value.clone()).map_err(|e| format!("cookie parse failed: {e}"))
}

fn account_dir(account_path: &Path) -> PathBuf {
    account_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn resolve_cookie_path(account_path: &Path, cookie_field: &str) -> PathBuf {
    let p = PathBuf::from(cookie_field);
    if p.is_absolute() {
        p
    } else {
        account_dir(account_path).join(p)
    }
}

impl ZaloBot {
    /// Login bằng cookie từ account.json (định dạng JS cũ, xem header file).
    pub async fn login_cookie(path: &Path, self_listen: bool) -> Result<Self, String> {
        let raw = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let parsed: serde_json::Value =
            serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        let imei = parsed
            .get("imei")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let user_agent = parsed
            .get("userAgent")
            .or_else(|| parsed.get("user_agent"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if imei.is_empty() || user_agent.is_empty() {
            return Err("account.json thiếu imei hoặc userAgent".to_string());
        }
        let cookies: Vec<ZaloCookie> = match parsed.get("cookie") {
            Some(serde_json::Value::String(file)) => {
                let cookie_path = resolve_cookie_path(path, file);
                let cookie_raw = std::fs::read_to_string(&cookie_path)
                    .map_err(|e| format!("đọc {}: {e}", cookie_path.display()))?;
                let cookie_val: serde_json::Value =
                    serde_json::from_str(&cookie_raw).map_err(|e| e.to_string())?;
                parse_cookies(&cookie_val)?
            }
            Some(serde_json::Value::Array(_)) => {
                parse_cookies(parsed.get("cookie").unwrap())?
            }
            _ => match parsed.get("cookies") {
                Some(v) => parse_cookies(v)?,
                None => return Err("account.json thiếu cookie".to_string()),
            },
        };
        if cookies.is_empty() {
            return Err("cookie rỗng".to_string());
        }
        let client = ZaloClient::new(Options {
            self_listen,
            ..Default::default()
        });
        let api = client
            .login(Credentials {
                imei: imei.clone(),
                cookie: cookies,
                user_agent: user_agent.clone(),
                language: Some("vi".to_string()),
            })
            .await
            .map_err(|e| e.to_string())?;
        let uid = api.uid().to_string();
        Ok(Self {
            api,
            uid,
            listener: std::sync::Mutex::new(None),
        })
    }

    /// Login bằng QR: hiện QR (lưu file qr.png nếu có qr_path), chờ quét,
    /// rồi tự sinh imei, ghi account.json + cookie.json, login tiếp để có ZaloApi.
    /// Trả về bot đã login. Hết hạn/bị từ chối thì trả Err, caller tự retry
    /// như JS cũ (tối đa 8 lần).
    pub async fn login_qr(
        user_agent: &str,
        account_path: &Path,
        qr_path: Option<&Path>,
        self_listen: bool,
    ) -> Result<Self, String> {
        let mut ctx = create_context(30, 685);
        let store = Arc::new(reqwest_cookie_store::CookieStoreMutex::new(
            cookie_store::CookieStore::new(None),
        ));
        init_http(&ctx, store).await.map_err(|e| e.to_string())?;
        let qr_path_str = qr_path.map(|p| p.to_string_lossy().to_string());
        let callback = Box::new(move |event: LoginQrEvent| match event {
            LoginQrEvent::QrGenerated { code, .. } => {
                println!("[zalo] QR đã tạo (code {code}) — quét bằng Zalo để đăng nhập");
            }
            LoginQrEvent::QrScanned {
                display_name, ..
            } => {
                println!("[zalo] Đã quét QR ({display_name}), chờ xác nhận trên điện thoại");
            }
            LoginQrEvent::QrDeclined { .. } => {
                println!("[zalo] QR bị từ chối");
            }
            LoginQrEvent::QrExpired => {
                println!("[zalo] QR hết hạn");
            }
            LoginQrEvent::GotLoginInfo => {
                println!("[zalo] Đã lấy thông tin đăng nhập");
            }
            LoginQrEvent::Error(msg) => {
                println!("[zalo] QR lỗi: {msg}");
            }
        });
        let result = login_qr(
            &mut ctx,
            LoginQrOptions {
                user_agent: user_agent.to_string(),
                qr_path: qr_path_str,
            },
            Some(callback),
        )
        .await
        .map_err(|e| e.to_string())?;
        #[allow(deprecated)]
        let imei = generate_zalo_uuid(user_agent);
        // Ghi cookie + account để lần sau login bằng cookie.
        let dir = account_dir(account_path);
        let _ = std::fs::create_dir_all(&dir);
        let cookie_file = "cookie.json";
        let cookie_path = dir.join(cookie_file);
        let cookie_json = serde_json::to_string_pretty(&result.cookies)
            .map_err(|e| e.to_string())?;
        std::fs::write(&cookie_path, cookie_json).map_err(|e| e.to_string())?;
        let account_json = serde_json::json!({
            "imei": imei,
            "userAgent": user_agent,
            "cookie": cookie_file,
        });
        std::fs::write(
            account_path,
            serde_json::to_string_pretty(&account_json).map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        println!("[zalo] Đã lưu cookie vào {} và cập nhật {}", cookie_path.display(), account_path.display());
        // Login tiếp bằng cookie vừa lấy để có ZaloApi.
        Self::login_cookie(account_path, self_listen).await
    }
}
