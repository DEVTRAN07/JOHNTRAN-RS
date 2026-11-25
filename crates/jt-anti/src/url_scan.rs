//! Quét URL bằng Zalo scanURL cho anti_link / anti_danger_link — port
//! `isUnsafeLink` + `createUrlScanCache` trong `plugins/commands/anti.js`
//! (cache nằm trong [`crate::handle::AntiRates`]:
//! `url_scan_cached` / `url_scan_store`, an toàn 30s, không an toàn
//! 120s, tối đa 1000 URL). Pipeline trong [`crate::handle`] trả
//! [`crate::handle::AntiOutcome::NeedUrlScan`] khi gặp URL chưa cache
//! trong nhóm bật `anti_danger_link`; router quét từng URL rồi đưa URL
//! đầu tiên không an toàn (hoặc `None`) vào
//! [`crate::handle::apply_url_scan`].
//!
//! API Zalo thật (đã kiểm chứng từ source upstream `zalo-rs`, pin
//! d2ba2818 — `src/api/scan_url.rs` + `src/api/mod.rs:879`):
//! - `ZaloApi::scan_url(url)` → POST `{service}/api/scan-url`, params mã
//!   hóa `{"url": "<url>"}`, kèm `zpw_ver`/`zpw_type`
//!   (`make_url(..., true)`).
//! - Trả về JSON `data` (đã bóc envelope `{error_code, data}`):
//!   `isSafe === false` nghĩa là không an toàn (đúng JS
//!   `result?.isSafe === false`).
//! - Endpoint cần phiên đăng nhập đã mã hóa (cookie + AES trong
//!   `ApiClient`) nên KHÔNG gọi được bằng reqwest trần — router truyền
//!   vào một [`UrlScanner`] nối tới `ZaloBot::scan_url` (`jt-zalo`, bọc
//!   `ZaloApi::scan_url`, trả `Result<Value, String>`).
//!
//! Khớp JS:
//! - Link mời nhóm Zalo (`zalo.me/g/<id>`) → không an toàn ngay, không
//!   cần quét (dùng [`crate::handle::is_group_invite_url`]).
//! - `isSafe === false` (boolean false, so sánh chặt như JS) → không an
//!   toàn; thiếu field / không phải boolean → an toàn.
//! - Lỗi quét từng URL (mạng/session) → URL đó tính là an toàn và đi
//!   tiếp URL sau (JS: `.catch(() => false)` trong cache), lỗi được ghi
//!   lại trong [`UrlScanOutcome::failures`] để router log — không chặn
//!   pipeline.
//! - Quét theo đúng thứ tự URL trong tin; URL đầu tiên không an toàn
//!   thắng (đúng `apply_url_scan`).

use serde_json::Value;

/// Lỗi quét URL (mạng/session). Không panic, không chặn pipeline —
/// router chỉ log rồi đi tiếp (URL lỗi tính là an toàn, đúng JS).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlScanError {
    pub message: String,
}

impl UrlScanError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for UrlScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for UrlScanError {}

/// Một URL quét lỗi (ghi lại để router log; pipeline vẫn đi tiếp).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UrlScanFailure {
    pub url: String,
    pub error: UrlScanError,
}

/// Kết quả quét một loạt URL: URL đầu tiên không an toàn (nếu có) +
/// các URL quét lỗi (tính là an toàn, đúng JS).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UrlScanOutcome {
    /// URL đầu tiên không an toàn theo thứ tự trong tin, hoặc `None`
    /// nếu tất cả an toàn — đưa thẳng vào `apply_url_scan`.
    pub unsafe_url: Option<String>,
    /// Các URL quét lỗi (mạng/session) — đã tính là an toàn.
    pub failures: Vec<UrlScanFailure>,
}

impl UrlScanOutcome {
    /// Không có URL nào không an toàn.
    pub fn is_safe(&self) -> bool {
        self.unsafe_url.is_none()
    }
}

/// Nguồn quét URL thật — router implement bằng phiên Zalo đã đăng nhập
/// (`ZaloBot::scan_url` → `ZaloApi::scan_url`). Trả JSON thô
/// (`ScanUrlResponse = Value`); lỗi mạng/session → `Err`. Future trả về
/// là `Send` để router `.await` trực tiếp trên task listen.
pub trait UrlScanner: Send + Sync {
    fn scan_url(&self, url: &str) -> impl std::future::Future<Output = Result<Value, UrlScanError>> + Send;
}

/// Port `result?.isSafe === false` của JS: chỉ boolean `false` mới là
/// không an toàn (chuỗi `"false"`, `null`, thiếu field → an toàn).
/// Kiểm tra `isSafe` ở top-level trước (đúng shape `data` mà upstream
/// trả), fallback `data.isSafe` phòng khi caller truyền nguyên envelope.
pub fn scan_result_is_unsafe(result: &Value) -> bool {
    if let Some(safe) = result.get("isSafe").and_then(|v| v.as_bool()) {
        return !safe;
    }
    let nested = result
        .get("data")
        .and_then(|data| data.get("isSafe"))
        .and_then(|v| v.as_bool());
    matches!(nested, Some(false))
}

/// Quét 1 URL: link mời nhóm Zalo → không an toàn ngay, không gọi
/// scanner (đúng JS `isUnsafeLink`); còn lại gọi scanner rồi xét
/// `isSafe`. Lỗi scanner → `Err` để caller quyết định (orchestrator
/// dưới đây tính URL lỗi là an toàn và đi tiếp, đúng JS).
pub async fn scan_one_url(url: &str, scanner: &impl UrlScanner) -> Result<bool, UrlScanError> {
    if crate::handle::is_group_invite_url(url) {
        return Ok(true);
    }
    let result = scanner.scan_url(url).await?;
    Ok(scan_result_is_unsafe(&result))
}

/// Quét các URL theo đúng thứ tự trong tin, trả URL đầu tiên không an
/// toàn (hoặc `None`). Dừng ngay khi gặp URL không an toàn; URL quét
/// lỗi tính là an toàn, ghi vào `failures`, đi tiếp URL sau (đúng JS
/// `.catch(() => false)`).
pub async fn scan_urls_first_unsafe(
    urls: &[String],
    scanner: &impl UrlScanner,
) -> UrlScanOutcome {
    let mut outcome = UrlScanOutcome::default();
    for url in urls {
        match scan_one_url(url, scanner).await {
            Ok(true) => {
                outcome.unsafe_url = Some(url.clone());
                return outcome;
            }
            Ok(false) => {}
            Err(error) => outcome.failures.push(UrlScanFailure {
                url: url.clone(),
                error,
            }),
        }
    }
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// Scanner giả: tra kết quả theo URL, ghi lại thứ tự các lần gọi.
    struct FakeScanner {
        results: HashMap<String, Result<Value, UrlScanError>>,
        calls: Mutex<Vec<String>>,
    }

    impl FakeScanner {
        fn new(pairs: &[(&str, Result<Value, UrlScanError>)]) -> Self {
            Self {
                results: pairs
                    .iter()
                    .map(|(url, result)| (url.to_string(), clone_result(result)))
                    .collect(),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    fn clone_result(result: &Result<Value, UrlScanError>) -> Result<Value, UrlScanError> {
        match result {
            Ok(value) => Ok(value.clone()),
            Err(err) => Err(err.clone()),
        }
    }

    impl UrlScanner for FakeScanner {
        async fn scan_url(&self, url: &str) -> Result<Value, UrlScanError> {
            self.calls.lock().unwrap().push(url.to_string());
            self.results
                .get(url)
                .map(clone_result)
                .unwrap_or_else(|| Ok(json!({"isSafe": true})))
        }
    }

    fn safe() -> Result<Value, UrlScanError> {
        Ok(json!({"isSafe": true}))
    }

    fn unsafe_() -> Result<Value, UrlScanError> {
        Ok(json!({"isSafe": false}))
    }

    fn failed(msg: &str) -> Result<Value, UrlScanError> {
        Err(UrlScanError::new(msg))
    }

    #[test]
    fn scan_result_is_unsafe_dung_js() {
        assert!(scan_result_is_unsafe(&json!({"isSafe": false})));
        assert!(!scan_result_is_unsafe(&json!({"isSafe": true})));
        // Thiếu field / null / chuỗi "false" → an toàn (JS === false chặt).
        assert!(!scan_result_is_unsafe(&json!({})));
        assert!(!scan_result_is_unsafe(&json!({"isSafe": null})));
        assert!(!scan_result_is_unsafe(&json!({"isSafe": "false"})));
        // Fallback envelope data.isSafe.
        assert!(scan_result_is_unsafe(
            &json!({"data": {"isSafe": false}})
        ));
        assert!(!scan_result_is_unsafe(
            &json!({"data": {"isSafe": true}})
        ));
    }

    #[tokio::test]
    async fn scan_one_url_link_moi_nhom_khong_can_scanner() {
        let scanner = FakeScanner::new(&[]);
        assert!(
            scan_one_url("https://zalo.me/g/abc123", &scanner)
                .await
                .unwrap()
        );
        assert!(scanner.calls().is_empty(), "invite không gọi scanURL");
        // Có www. + path chuẩn vẫn là invite; host khác thì không.
        assert!(
            scan_one_url("https://www.zalo.me/g/abc123/", &scanner)
                .await
                .unwrap()
        );
        assert!(
            !scan_one_url("https://zalo.me/u/123", &scanner)
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn scan_one_url_safe_unsafe_loi() {
        let scanner = FakeScanner::new(&[
            ("https://safe.example", safe()),
            ("https://bad.example", unsafe_()),
            ("https://loi.example", failed("mạng lỗi")),
        ]);
        assert!(
            !scan_one_url("https://safe.example", &scanner)
                .await
                .unwrap()
        );
        assert!(
            scan_one_url("https://bad.example", &scanner)
                .await
                .unwrap()
        );
        let err = scan_one_url("https://loi.example", &scanner)
            .await
            .unwrap_err();
        assert_eq!(err.message, "mạng lỗi");
    }

    #[tokio::test]
    async fn scan_urls_first_unsafe_dung_ngay_url_dau_tien() {
        let scanner = FakeScanner::new(&[
            ("https://a.example", safe()),
            ("https://b.example", unsafe_()),
            ("https://c.example", unsafe_()),
        ]);
        let urls = vec![
            "https://a.example".to_string(),
            "https://b.example".to_string(),
            "https://c.example".to_string(),
        ];
        let outcome = scan_urls_first_unsafe(&urls, &scanner).await;
        assert_eq!(outcome.unsafe_url.as_deref(), Some("https://b.example"));
        assert!(outcome.failures.is_empty());
        // Dừng ngay ở URL không an toàn đầu tiên, không quét URL sau.
        assert_eq!(
            scanner.calls(),
            vec!["https://a.example", "https://b.example"]
        );
    }

    #[tokio::test]
    async fn scan_urls_loi_tung_url_di_tiep_tim_unsafe_sau() {
        let scanner = FakeScanner::new(&[
            ("https://loi.example", failed("timeout")),
            ("https://bad.example", unsafe_()),
        ]);
        let urls = vec![
            "https://loi.example".to_string(),
            "https://bad.example".to_string(),
        ];
        let outcome = scan_urls_first_unsafe(&urls, &scanner).await;
        assert_eq!(outcome.unsafe_url.as_deref(), Some("https://bad.example"));
        assert_eq!(outcome.failures.len(), 1);
        assert_eq!(outcome.failures[0].url, "https://loi.example");
        assert_eq!(outcome.failures[0].error.message, "timeout");
    }

    #[tokio::test]
    async fn scan_urls_tat_ca_loi_thi_none_va_ghi_failures() {
        let scanner = FakeScanner::new(&[("https://loi.example", failed("timeout"))]);
        let urls = vec!["https://loi.example".to_string()];
        let outcome = scan_urls_first_unsafe(&urls, &scanner).await;
        assert!(outcome.is_safe());
        assert_eq!(outcome.unsafe_url, None);
        assert_eq!(outcome.failures.len(), 1);
    }

    #[tokio::test]
    async fn scan_urls_rong_khong_goi_scanner() {
        let scanner = FakeScanner::new(&[]);
        let outcome = scan_urls_first_unsafe(&[], &scanner).await;
        assert!(outcome.is_safe());
        assert!(scanner.calls().is_empty());
    }
}
