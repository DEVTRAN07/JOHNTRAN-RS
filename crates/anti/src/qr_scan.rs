//! Giải mã QR trong ảnh cho anti_qr — port `decodeQrFromImageBuffer` +
//! `imageContainsQr` trong `plugins/commands/anti.js` (Jimp + jsQR → crate
//! `image` + `rqrr`). Pipeline trong [`crate::handle`] trả
//! [`crate::handle::AntiOutcome::NeedQrDecode`] khi gặp ảnh thường trong
//! nhóm bật `anti_qr`; router tải ảnh + giải mã QR rồi đưa `qr_found`
//! vào [`crate::handle::apply_qr_verdict`].
//!
//! Khớp JS:
//! - Ảnh tối đa 5MB (`ANTI_QR_MAX_IMAGE_BYTES`); rỗng/quá lớn → không có QR.
//! - Tải ảnh: timeout 5000ms, không retry; content-type có mà không bắt
//!   đầu bằng `image/` → không phải ảnh.
//! - Giải mã QR: ảnh đọc được nhưng không có QR → `None`; QR giải mã
//!   được → `Some(nội dung)` (chuỗi QR, vd link).
//!
//! Khác JS (ghi rõ):
//! - JS chạy Jimp/jsQR trong worker thread (timeout 8000ms); ở đây giải
//!   mã là CPU thuần — router PHẢI gọi `decode_qr_from_bytes` (và các hàm
//!   tải + giải mã) trong `tokio::task::spawn_blocking` để không chặn
//!   đường trả lời (giống chỉ dẫn `createWebp` của /stk).
//! - Lỗi (URL sai, HTTP không 2xx, lỗi mạng, ảnh hỏng/quá lớn) trả `Err`
//!   rõ — router gọi `apply_qr_verdict` với `qr_found=false` để pipeline
//!   đi tiếp như JS (`imageContainsQr` catch rồi trả `false`).
//! - Không gọi API Zalo trong file này.

use std::time::Duration;

use crate::handle::ANTI_QR_MAX_IMAGE_BYTES;

/// Timeout tải ảnh — đúng JS `imageContainsQr` (`timeout: 5000`,
/// `retries: 0`).
pub const QR_DOWNLOAD_TIMEOUT_MS: u64 = 5000;

/// Lỗi tải/giải mã QR. Không panic, không chặn pipeline — router chỉ log
/// rồi gọi `apply_qr_verdict` với `qr_found=false`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrScanError {
    pub message: String,
}

impl QrScanError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl std::fmt::Display for QrScanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for QrScanError {}

/// Ảnh đã tải về — bytes + content-type server trả (vd `image/jpeg`).
#[derive(Debug, Clone)]
pub struct DownloadedImage {
    pub bytes: Vec<u8>,
    pub content_type: String,
}

/// Cấu hình tải ảnh QR.
#[derive(Debug, Clone)]
pub struct QrScanConfig {
    /// Timeout mỗi lần tải — mặc định 5000ms như JS.
    pub timeout: Duration,
    /// Giới hạn bytes ảnh — mặc định `ANTI_QR_MAX_IMAGE_BYTES` (5MB) như JS.
    pub max_bytes: usize,
}

impl Default for QrScanConfig {
    fn default() -> Self {
        Self {
            timeout: Duration::from_millis(QR_DOWNLOAD_TIMEOUT_MS),
            max_bytes: ANTI_QR_MAX_IMAGE_BYTES as usize,
        }
    }
}

impl QrScanConfig {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }
}

/// Tải ảnh từ URL — đúng JS `imageContainsQr`: chỉ http/https, timeout
/// 5000ms, không retry, content-type có mà không bắt đầu bằng `image/`
/// thì lỗi, ảnh quá `max_bytes` thì lỗi trước khi tải hết (nhờ
/// content-length) và kiểm tra lại sau khi tải xong.
pub async fn download_image_bytes(
    image_url: &str,
    config: &QrScanConfig,
) -> Result<DownloadedImage, QrScanError> {
    let parsed = reqwest::Url::parse(image_url)
        .map_err(|_| QrScanError::new("URL ảnh không hợp lệ"))?;
    if parsed.scheme() != "http" && parsed.scheme() != "https" {
        return Err(QrScanError::new("URL ảnh không hợp lệ"));
    }
    // Client dùng chung cả bot (config::shared_client) — timeout
    // trước đây đặt ở client, giờ đặt ở mức request cho tương đương.
    let client = config::shared_client();
    let response = client
        .get(image_url)
        .timeout(config.timeout)
        .send()
        .await
        .map_err(|err| QrScanError::new(format!("Không tải được ảnh: {err}")))?;
    let status = response.status();
    if !status.is_success() {
        return Err(QrScanError::new(format!(
            "Tải ảnh trả về HTTP {}",
            status.as_u16()
        )));
    }
    if let Some(len) = response.content_length() {
        if len > config.max_bytes as u64 {
            return Err(QrScanError::new(format!(
                "Ảnh vượt quá giới hạn {} byte",
                config.max_bytes
            )));
        }
    }
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .to_string();
    if !content_type.is_empty()
        && !content_type
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase()
            .starts_with("image/")
    {
        return Err(QrScanError::new(format!(
            "URL không trả về ảnh (content-type: {content_type})"
        )));
    }
    let bytes = response
        .bytes()
        .await
        .map_err(|err| QrScanError::new(format!("Không đọc được ảnh: {err}")))?;
    if bytes.len() > config.max_bytes {
        return Err(QrScanError::new(format!(
            "Ảnh vượt quá giới hạn {} byte",
            config.max_bytes
        )));
    }
    Ok(DownloadedImage {
        bytes: bytes.to_vec(),
        content_type,
    })
}

/// Giải mã QR trong bytes ảnh — đúng JS `decodeQrFromImageBuffer`:
/// rỗng/quá 5MB → `Ok(None)`; ảnh đọc được nhưng không có QR (hoặc QR
/// lỗi không sửa được) → `Ok(None)`; QR giải mã được → `Some(nội dung)`.
/// Ảnh hỏng/không đúng định dạng → `Err` rõ.
///
/// CPU thuần (decode + `PreparedImage::prepare` quét toàn ảnh) — chỉ gọi
/// trong `tokio::task::spawn_blocking`.
pub fn decode_qr_from_bytes(bytes: &[u8]) -> Result<Option<String>, QrScanError> {
    if bytes.is_empty() || bytes.len() > ANTI_QR_MAX_IMAGE_BYTES as usize {
        return Ok(None);
    }
    let img = image::load_from_memory(bytes)
        .map_err(|err| QrScanError::new(format!("Không đọc được ảnh: {err}")))?;
    let gray = img.to_luma8();
    let mut prepared = rqrr::PreparedImage::prepare(gray);
    let grids = prepared.detect_grids();
    for grid in &grids {
        if let Ok((_meta, content)) = grid.decode() {
            if !content.is_empty() {
                return Ok(Some(content));
            }
        }
    }
    Ok(None)
}

/// Tải ảnh rồi giải mã QR — gộp 2 bước trên cho router. CPU decode chạy
/// ngay trong hàm này nên router nên gọi cả hàm trong `spawn_blocking`,
/// hoặc tự tách `download_image_bytes` + `decode_qr_from_bytes`.
pub async fn decode_qr_from_image_url(
    image_url: &str,
    config: &QrScanConfig,
) -> Result<Option<String>, QrScanError> {
    let downloaded = download_image_bytes(image_url, config).await?;
    decode_qr_from_bytes(&downloaded.bytes)
}

/// Ảnh có chứa mã QR không — đúng JS `imageContainsQr`, là thứ router
/// cần để gọi `apply_qr_verdict(input, pending, qr_found)`.
/// `Err` (tải lỗi / ảnh hỏng) → router coi như `false` như JS.
pub async fn image_contains_qr(
    image_url: &str,
    config: &QrScanConfig,
) -> Result<bool, QrScanError> {
    Ok(decode_qr_from_image_url(image_url, config)
        .await?
        .is_some())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Tạo PNG QR thật trong test (dev-dependency `qrcode`): mã hóa URL
    /// rồi render Luma 200x200, encode PNG trong bộ nhớ.
    fn make_qr_png(content: &str) -> Vec<u8> {
        let code = qrcode::QrCode::new(content).unwrap();
        let img = code
            .render::<image::Luma<u8>>()
            .min_dimensions(200, 200)
            .build();
        let mut png = Vec::new();
        image::DynamicImage::ImageLuma8(img)
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                image::ImageFormat::Png,
            )
            .unwrap();
        png
    }

    /// PNG trắng 100x100 (không có QR), tạo bằng crate `image`.
    fn make_white_png() -> Vec<u8> {
        let white = image::GrayImage::from_pixel(100, 100, image::Luma([255u8]));
        let mut png = Vec::new();
        image::DynamicImage::ImageLuma8(white)
            .write_to(
                &mut std::io::Cursor::new(&mut png),
                image::ImageFormat::Png,
            )
            .unwrap();
        png
    }

    #[test]
    fn decode_qr_png_that_ra_noi_dung() {
        let png = make_qr_png("https://example.com/qr-test");
        assert!(!png.is_empty());
        let found = decode_qr_from_bytes(&png).unwrap();
        assert_eq!(found.as_deref(), Some("https://example.com/qr-test"));
    }

    #[test]
    fn decode_anh_trang_khong_co_qr() {
        let png = make_white_png();
        assert_eq!(decode_qr_from_bytes(&png).unwrap(), None);
    }

    #[test]
    fn decode_rong_va_qua_lon_tra_none() {
        assert_eq!(decode_qr_from_bytes(&[]).unwrap(), None);
        let huge = vec![0u8; ANTI_QR_MAX_IMAGE_BYTES as usize + 1];
        assert_eq!(decode_qr_from_bytes(&huge).unwrap(), None);
    }

    #[test]
    fn decode_anh_hong_tra_err_ro() {
        let err = decode_qr_from_bytes(b"khong phai anh, chi la text")
            .unwrap_err();
        assert!(
            err.message.starts_with("Không đọc được ảnh:"),
            "message: {}",
            err.message
        );
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    /// Server giả: nhận 1 request GET rồi trả status + content-type +
    /// body cho trước; trả về URL + handle chứa request đã nhận.
    async fn run_mock_image_server(
        response_status: u16,
        content_type: Option<&str>,
        body: &[u8],
    ) -> (String, tokio::task::JoinHandle<Vec<u8>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .unwrap();
        let addr = listener.local_addr().unwrap();
        let body = body.to_vec();
        let content_type = content_type.map(str::to_string);
        let handle = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut request = Vec::new();
            loop {
                let n = socket.read(&mut buf).await.unwrap();
                if n == 0 {
                    break;
                }
                request.extend_from_slice(&buf[..n]);
                if find_subslice(&request, b"\r\n\r\n").is_some() {
                    break;
                }
                if request.len() > 1_000_000 {
                    break;
                }
            }
            let ctype = content_type
                .map(|c| format!("Content-Type: {c}\r\n"))
                .unwrap_or_default();
            let response = format!(
                "HTTP/1.1 {status} OK\r\n{ctype}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len(),
                status = response_status,
            );
            let mut out = response.into_bytes();
            out.extend_from_slice(&body);
            socket.write_all(&out).await.unwrap();
            socket.flush().await.unwrap();
            request
        });
        (
            format!("http://127.0.0.1:{}/a.png", addr.port()),
            handle,
        )
    }

    #[tokio::test]
    async fn image_contains_qr_dung_server_gia() {
        let png = make_qr_png("https://example.com/qr-test");
        let (url, handle) =
            run_mock_image_server(200, Some("image/png"), &png).await;
        let found = image_contains_qr(&url, &QrScanConfig::default())
            .await
            .unwrap();
        assert!(found);
        let request = String::from_utf8(handle.await.unwrap()).unwrap();
        assert!(request.starts_with("GET /a.png"));
    }

    #[tokio::test]
    async fn decode_qr_from_image_url_tra_noi_dung() {
        let png = make_qr_png("https://example.com/qr-test");
        let (url, _handle) =
            run_mock_image_server(200, Some("image/png"), &png).await;
        let content = decode_qr_from_image_url(&url, &QrScanConfig::default())
            .await
            .unwrap();
        assert_eq!(content.as_deref(), Some("https://example.com/qr-test"));
    }

    #[tokio::test]
    async fn anh_trang_qua_server_gia_khong_co_qr() {
        let png = make_white_png();
        let (url, _handle) =
            run_mock_image_server(200, Some("image/png"), &png).await;
        let found = image_contains_qr(&url, &QrScanConfig::default())
            .await
            .unwrap();
        assert!(!found);
    }

    #[tokio::test]
    async fn content_type_khong_phai_anh_thi_err() {
        let png = make_qr_png("https://example.com/qr-test");
        let (url, _handle) =
            run_mock_image_server(200, Some("text/html"), &png).await;
        let err = image_contains_qr(&url, &QrScanConfig::default())
            .await
            .unwrap_err();
        assert!(
            err.message.contains("không trả về ảnh"),
            "message: {}",
            err.message
        );
    }

    #[tokio::test]
    async fn http_loi_thi_err() {
        let (url, _handle) =
            run_mock_image_server(404, Some("image/png"), b"not found").await;
        let err = image_contains_qr(&url, &QrScanConfig::default())
            .await
            .unwrap_err();
        assert_eq!(err.message, "Tải ảnh trả về HTTP 404");
    }

    #[tokio::test]
    async fn anh_vuot_gioi_han_thi_err() {
        // Giới hạn 10 byte, body là PNG QR thật (lớn hơn nhiều) → lỗi
        // ở bước kiểm tra sau khi tải (không có content-length lừa được).
        let png = make_qr_png("https://example.com/qr-test");
        let (url, _handle) =
            run_mock_image_server(200, Some("image/png"), &png).await;
        let config = QrScanConfig::default().max_bytes(10);
        let err = image_contains_qr(&url, &config).await.unwrap_err();
        assert!(
            err.message.contains("vượt quá giới hạn 10 byte"),
            "message: {}",
            err.message
        );
    }

    #[tokio::test]
    async fn url_sai_thi_err() {
        let err = image_contains_qr("ftp://example.com/a.png", &QrScanConfig::default())
            .await
            .unwrap_err();
        assert_eq!(err.message, "URL ảnh không hợp lệ");
        let err = image_contains_qr("khong-phai-url", &QrScanConfig::default())
            .await
            .unwrap_err();
        assert_eq!(err.message, "URL ảnh không hợp lệ");
    }
}
