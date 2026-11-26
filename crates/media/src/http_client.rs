// HttpClient có allowlist host — tách từ binary http-client cũ
// (phần struct/impl; phần main đọc stdin giữ ở src/bin/http-client.rs).
// Lưu ý: music-cmd (music) có một HttpClient riêng đơn giản hơn;
// hai bản này chưa hợp nhất — phase sau gộp khi làm music in-process.

use reqwest::Client;
use std::time::Duration;

/// Client reqwest có timeout + pool tái dùng cho các binary media:
/// trước đây mỗi binary `Client::new()` không timeout — API treo thì
/// lệnh treo tới khi `run_binary` (30s) cứu, lãng phí cả cửa sổ.
pub fn timed_client(timeout_secs: u64) -> Client {
    Client::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .connect_timeout(Duration::from_secs(5))
        .gzip(true)
        .build()
        .unwrap_or_else(|_| Client::new())
}

pub struct HttpError {
    pub message: String,
}

pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
    pub content_type: String,
}

pub struct HttpClient {
    allowed_hosts: Vec<String>,
    client: Client,
}

impl HttpClient {
    pub fn new(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            // Build 1 lần, tái dùng pool/TLS + timeout 30s (trước đây
            // `request()` build client mới mỗi lần gọi, không timeout).
            client: timed_client(30),
        }
    }

    pub fn allowed_hosts(&self) -> &[String] {
        &self.allowed_hosts
    }

    pub fn host_allowed(&self, url: &str) -> bool {
        let host = host_of(url);
        if self.allowed_hosts.is_empty() { return true; }
        self.allowed_hosts.iter().any(|a| host == *a || host.ends_with(&format!(".{a}")))
    }

    pub async fn request(&self, url: &str, method: &str, headers: Option<serde_json::Value>, body: Option<String>) -> Result<Response, HttpError> {
        if !self.host_allowed(url) { return Err(HttpError { message: format!("host not allowed: {url}") }); }
        let client = &self.client;
        let m = method.to_uppercase();
        let mut req = client.request(m.parse().unwrap_or(reqwest::Method::GET), url);
        if let Some(h) = headers { if let Some(obj) = h.as_object() { for (k, v) in obj { if let Some(s) = v.as_str() { req = req.header(k, s); } } } }
        if let Some(b) = body { req = req.body(b); }
        let resp = req.send().await.map_err(|e| HttpError { message: e.to_string() })?;
        let status = resp.status().as_u16();
        let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let bytes = resp.bytes().await.map_err(|e| HttpError { message: e.to_string() })?.to_vec();
        Ok(Response { status, body: bytes, content_type: ct })
    }

    pub async fn get_json(&self, url: &str, headers: Option<serde_json::Value>) -> Result<serde_json::Value, HttpError> {
        let r = self.request(url, "GET", headers, None).await?;
        serde_json::from_slice(&r.body).map_err(|e| HttpError { message: e.to_string() })
    }

    pub async fn get_buffer(&self, url: &str, headers: Option<serde_json::Value>) -> Result<Vec<u8>, HttpError> {
        let r = self.request(url, "GET", headers, None).await?;
        Ok(r.body)
    }
}

fn host_of(url: &str) -> String {
    if let Some(rest) = url.split("://").nth(1) { rest.split('/').next().unwrap_or("").split(':').next().unwrap_or("").to_string() } else { String::new() }
}
