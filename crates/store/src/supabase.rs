// Port từ core/storage/supabase.js (bản JS cũ).
// Trước đây file này rỗng 0 dòng và StoreBackend::Supabase chỉ chạm
// mirror trong RAM — set() luôn Ok nhưng không gọi mạng bao giờ,
// dữ liệu mất khi restart mà không báo lỗi.
//
// Bản này dùng trực tiếp PostgREST của Supabase, không cần SDK:
//   GET    {url}/rest/v1/{table}?select=id,data
//   GET    {url}/rest/v1/{table}?id=eq.{id}&select=id,data
//   POST   {url}/rest/v1/{table}  (Prefer: resolution=merge-duplicates = upsert)
//   DELETE {url}/rest/v1/{table}?id=eq.{id}
// Header bắt buộc: apikey + Authorization: Bearer <service_role key>.
// service_role bỏ qua RLS (schema đã bật RLS cho bot_*), anon key sẽ bị 401/403.
//
// Ánh xạ key phẳng của Store sang bảng (giữ nguyên key làm id để không
// đụng độ, giống mirror cũ):
//   "metric:..."          -> bot_metrics
//   "admin:..." / "support:..." -> bot_users
//   "BotStats:..."        -> bot_stats
//   còn lại (thread_id)   -> bot_threads
// Bảng bot_media_cache trong JS cũ không có trong schema.sql nên được
// xử lý như bảng thiếu: bỏ qua, không fail sync.
//
// Encode value (Store lưu String, Supabase lưu jsonb):
//   - value parse được thành JSON (object/array/number/bool) -> lưu nguyên.
//   - value là chuỗi thường ("hello") -> lưu {"value": "hello"}.
// Decode ngược lại: object chỉ có {"value": "<string>"} -> trả string đó,
// còn lại trả data.to_string(). Nhờ vậy ThreadData (JSON object),
// metric "42" và admin "1" đều đọc lại đúng.

use crate::{DashMap, StoreError};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::Duration;

pub const TABLES: [&str; 4] = ["bot_threads", "bot_users", "bot_metrics", "bot_stats"];

pub fn table_for_key(key: &str) -> &'static str {
    if key.starts_with("metric:") {
        "bot_metrics"
    } else if key.starts_with("admin:") || key.starts_with("support:") {
        "bot_users"
    } else if key.starts_with("BotStats:") || key.starts_with("bot_stats:") {
        "bot_stats"
    } else {
        "bot_threads"
    }
}

pub fn encode_value(value: &str) -> Value {
    match serde_json::from_str::<Value>(value) {
        Ok(v) if !v.is_null() => v,
        _ => json!({ "value": value }),
    }
}

pub fn decode_value(data: &Value) -> String {
    if let Some(obj) = data.as_object() {
        if obj.len() == 1 {
            if let Some(Value::String(s)) = obj.get("value") {
                return s.clone();
            }
        }
    }
    data.to_string()
}

/// Tổng số record trong PostgREST Content-Range, ví dụ "0-999/1234".
/// Không có tổng số (dấu "*") thì không được xem snapshot là đầy đủ.
fn parse_content_range_total(value: &str) -> Option<usize> {
    let (_, total) = value.rsplit_once('/')?;
    if total.trim() == "*" {
        None
    } else {
        total.trim().parse().ok()
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{:02X}", b)),
        }
    }
    out
}

fn classify_error(msg: &str) -> &'static str {
    let lower = msg.to_lowercase();
    let net = [
        "fetch failed",
        "econnreset",
        "enotfound",
        "eai_again",
        "getaddrinfo",
        "econnrefused",
        "etimedout",
        "timeout",
        "abort",
        "socket",
        "network",
        "connection",
        "dns",
    ];
    let cfg = [
        "invalid api key",
        "jwt",
        "row level security",
        "unauthorized",
        "permission denied",
        "invalid api key",
        "api key",
    ];
    if net.iter().any(|p| lower.contains(p)) {
        return "network";
    }
    if cfg.iter().any(|p| lower.contains(p)) {
        return "config";
    }
    "unknown"
}

fn is_missing_table(status: u16, body: &str) -> bool {
    if status == 404 {
        return true;
    }
    let lower = body.to_lowercase();
    lower.contains("could not find the table") || lower.contains("pgrst205")
}

pub struct SupabaseClient {
    base_url: String,
    key: String,
    client: reqwest::Client,
    mirror: DashMap<String, String>,
    /// Bảng đã sync thành công (hoặc xác nhận không tồn tại). Key vắng mặt
    /// ở bảng này là None từ mirror, không cần HTTP GET lặp lại mỗi lần.
    loaded_tables: Mutex<HashSet<String>>,
}

impl SupabaseClient {
    pub fn new(url: &str, key: &str) -> Self {
        let base_url = url.trim_end_matches('/').to_string();
        Self {
            base_url,
            key: key.to_string(),
            client: reqwest::Client::new(),
            mirror: DashMap::new(),
            loaded_tables: Mutex::new(HashSet::new()),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn mirror(&self) -> &DashMap<String, String> {
        &self.mirror
    }

    fn rest_url(&self, table: &str) -> String {
        format!("{}/rest/v1/{}", self.base_url, table)
    }

    fn auth_headers(&self, req: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        req.header("apikey", &self.key)
            .header("Authorization", format!("Bearer {}", self.key))
            .header("Content-Type", "application/json")
    }

    /// Tải toàn bộ các bảng vào mirror, giống sync() bản JS.
    /// Bảng thiếu được bỏ qua. Chỉ lỗi khi không bảng nào tải được.
    pub async fn sync(&self) -> Result<(), StoreError> {
        let mut any_success = false;
        let mut first_error: Option<String> = None;
        for table in TABLES {
            match self.fetch_table(table).await {
                Ok((rows, complete)) => {
                    any_success = true;
                    for (id, data) in rows {
                        self.mirror.insert(id, decode_value(&data));
                    }
                    // Negative lookup chỉ hợp lệ khi PostgREST xác nhận
                    // đã tải đủ toàn bộ bảng, không phải trang đầu bị giới hạn.
                    if complete {
                        self.loaded_tables
                            .lock()
                            .unwrap()
                            .insert(table.to_string());
                    }
                }
                Err(e) => {
                    let msg = e.to_string();
                    // Bảng thiếu là trạng thái đã biết: các key của bảng này
                    // trả None từ cache, không gọi GET 404 lặp trên từng event.
                    if msg.contains("missing-table") {
                        self.loaded_tables
                            .lock()
                            .unwrap()
                            .insert(table.to_string());
                        continue;
                    }
                    if first_error.is_none() {
                        first_error = Some(msg);
                    }
                }
            }
        }
        if !any_success {
            if let Some(msg) = first_error {
                let kind = classify_error(&msg);
                return Err(StoreError::Other(format!(
                    "supabase sync failed ({kind}): {msg}"
                )));
            }
            return Err(StoreError::Other(
                "supabase sync failed: no table could be loaded".to_string(),
            ));
        }
        Ok(())
    }

    async fn fetch_table(
        &self,
        table: &str,
    ) -> Result<(Vec<(String, Value)>, bool), StoreError> {
        let url = format!("{}?select=id,data", self.rest_url(table));
        let resp = self
            .auth_headers(self.client.get(&url))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| StoreError::Other(format!("supabase {table}: {e}")))?;
        let status = resp.status().as_u16();
        let reported_total = resp
            .headers()
            .get(reqwest::header::CONTENT_RANGE)
            .and_then(|value| value.to_str().ok())
            .and_then(parse_content_range_total);
        let body = resp.text().await.map_err(|e| {
            StoreError::Other(format!("supabase {table}: read body failed: {e}"))
        })?;
        if is_missing_table(status, &body) {
            return Err(StoreError::Other(format!(
                "missing-table: {table}"
            )));
        }
        if status >= 400 {
            return Err(StoreError::Other(format!(
                "supabase {table}: HTTP {status}: {body}"
            )));
        }
        let rows: Vec<Value> = serde_json::from_str(&body).map_err(|e| {
            StoreError::Other(format!("supabase {table}: parse failed: {e}"))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let id = row
                .get("id")
                .and_then(|v| v.as_str())
                .unwrap_or("")
                .to_string();
            if id.is_empty() {
                continue;
            }
            let data = row.get("data").cloned().unwrap_or(Value::Null);
            out.push((id, data));
        }
        let complete = reported_total.is_some_and(|total| out.len() >= total);
        Ok((out, complete))
    }

    pub async fn get(&self, key: &str) -> Result<Option<String>, StoreError> {
        if let Some(v) = self.mirror.get(&key.to_string()) {
            return Ok(Some(v));
        }
        let table = table_for_key(key);
        // sync() đã tải trọn bảng này (hoặc xác nhận bảng không có):
        // key không ở mirror là chưa tồn tại tại snapshot, trả None ngay.
        // Bảng sync lỗi không được đánh dấu nên vẫn fallback HTTP GET.
        if self.loaded_tables.lock().unwrap().contains(table) {
            return Ok(None);
        }
        let url = format!(
            "{}?id=eq.{}&select=id,data",
            self.rest_url(table),
            urlencode(key)
        );
        let resp = self
            .auth_headers(self.client.get(&url))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| StoreError::Other(format!("supabase get {table}: {e}")))?;
        let status = resp.status().as_u16();
        let body = resp.text().await.map_err(|e| {
            StoreError::Other(format!("supabase get {table}: read body failed: {e}"))
        })?;
        if is_missing_table(status, &body) {
            return Ok(None);
        }
        if status >= 400 {
            return Err(StoreError::Other(format!(
                "supabase get {table}: HTTP {status}: {body}"
            )));
        }
        let rows: Vec<Value> = serde_json::from_str(&body).map_err(|e| {
            StoreError::Other(format!("supabase get {table}: parse failed: {e}"))
        })?;
        if let Some(row) = rows.into_iter().next() {
            let data = row.get("data").cloned().unwrap_or(Value::Null);
            let decoded = decode_value(&data);
            self.mirror.insert(key.to_string(), decoded.clone());
            return Ok(Some(decoded));
        }
        Ok(None)
    }

    pub async fn set(&self, key: &str, value: &str) -> Result<(), StoreError> {
        let table = table_for_key(key);
        let payload = json!({
            "id": key,
            "data": encode_value(value),
        });
        let resp = self
            .auth_headers(self.client.post(self.rest_url(table)))
            .header("Prefer", "resolution=merge-duplicates, return=minimal")
            .timeout(Duration::from_secs(20))
            .json(&payload)
            .send()
            .await
            .map_err(|e| StoreError::Other(format!("supabase set {table}: {e}")))?;
        let status = resp.status().as_u16();
        if status >= 400 {
            let body = resp.text().await.unwrap_or_default();
            if is_missing_table(status, &body) {
                return Err(StoreError::Other(format!(
                    "supabase set {table}: missing table — chạy supabase/schema.sql trước"
                )));
            }
            return Err(StoreError::Other(format!(
                "supabase set {table}: HTTP {status}: {body}"
            )));
        }
        // Chỉ cập nhật mirror khi remote đã nhận — tránh báo Ok giả.
        self.mirror.insert(key.to_string(), value.to_string());
        Ok(())
    }

    pub async fn delete(&self, key: &str) -> Result<(), StoreError> {
        let table = table_for_key(key);
        let url = format!(
            "{}?id=eq.{}",
            self.rest_url(table),
            urlencode(key)
        );
        let resp = self
            .auth_headers(self.client.delete(&url))
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| StoreError::Other(format!("supabase delete {table}: {e}")))?;
        let status = resp.status().as_u16();
        if status == 404 {
            self.mirror.remove(&key.to_string());
            return Ok(());
        }
        if status >= 400 {
            let body = resp.text().await.unwrap_or_default();
            if is_missing_table(status, &body) {
                self.mirror.remove(&key.to_string());
                return Ok(());
            }
            return Err(StoreError::Other(format!(
                "supabase delete {table}: HTTP {status}: {body}"
            )));
        }
        self.mirror.remove(&key.to_string());
        Ok(())
    }

    pub async fn all(&self) -> Result<HashMap<String, String>, StoreError> {
        Ok(self.mirror.clone_inner())
    }

    pub fn status(&self) -> SupabaseStatus {
        SupabaseStatus {
            tables: TABLES.map(|s| s.to_string()).to_vec(),
            mirror_keys: self.mirror.clone_inner().len(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SupabaseStatus {
    pub tables: Vec<String>,
    pub mirror_keys: usize,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn content_range_total_is_required_for_complete_snapshot() {
        assert_eq!(parse_content_range_total("0-999/1000"), Some(1000));
        assert_eq!(parse_content_range_total("0-999/1234"), Some(1234));
        assert_eq!(parse_content_range_total("0-99/*"), None);
        assert_eq!(parse_content_range_total("invalid"), None);
        // Đủ 1000/1000 mới có thể cache negative lookup; 1000/1234 thì không.
        assert!(1000 >= parse_content_range_total("0-999/1000").unwrap());
        assert!(!(1000 >= parse_content_range_total("0-999/1234").unwrap()));
    }

    #[test]
    fn table_for_key_routing() {
        assert_eq!(table_for_key("metric:foo"), "bot_metrics");
        assert_eq!(table_for_key("admin:123"), "bot_users");
        assert_eq!(table_for_key("support:123"), "bot_users");
        assert_eq!(table_for_key("BotStats:foo"), "bot_stats");
        assert_eq!(table_for_key("123456789"), "bot_threads");
    }

    #[tokio::test]
    async fn missing_key_in_synced_table_is_a_local_cache_miss() {
        // Không cần Supabase server: bảng đã được sync nhưng key chưa có
        // phải trả None ngay, không gọi HTTP GET tới host không tồn tại.
        let client = SupabaseClient::new("http://127.0.0.1:1", "test-key");
        client
            .loaded_tables
            .lock()
            .unwrap()
            .insert("bot_threads".to_string());
        assert_eq!(client.get("new-group-id").await.unwrap(), None);
    }

    #[tokio::test]
    async fn unsynced_table_still_uses_remote_fallback() {
        // Khi sync chưa xác nhận bảng, get vẫn thử remote và trả lỗi mạng
        // thật thay vì giả định key không tồn tại.
        let client = SupabaseClient::new("http://127.0.0.1:1", "test-key");
        let result = client.get("new-group-id").await;
        assert!(result.is_err());
    }

    #[test]
    fn encode_decode_roundtrip() {
        // ThreadData JSON object -> lưu nguyên, đọc lại đúng.
        let obj = r#"{"prefix":"/","welcome":true}"#;
        let enc = encode_value(obj);
        assert_eq!(decode_value(&enc), obj);

        // Số dạng chuỗi "42" -> lưu số, đọc lại "42".
        assert_eq!(decode_value(&encode_value("42")), "42");

        // Chuỗi thường "hello" -> lưu {"value":"hello"}, đọc lại "hello".
        assert_eq!(decode_value(&encode_value("hello")), "hello");

        // Admin "1" -> đọc lại "1".
        assert_eq!(decode_value(&encode_value("1")), "1");
    }
}
