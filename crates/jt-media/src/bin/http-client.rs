// Binary `http-client` — đọc JSON spec từ stdin, GET/POST blocking, in JSON ra stdout.
// Giữ nguyên giao diện cũ. Phần HttpClient dùng chung (allowlist + DoH)
// nằm ở jt_media::http_client; binary này chỉ giữ đường stdin/stdout cũ
// cho bridge/panel gọi tạm (phase sau gọi in-process).
use serde::{Deserialize, Serialize};
use std::io::{self, Read};

#[derive(Deserialize)]
struct ReqSpec {
    url: String,
    method: Option<String>,
    headers: Option<serde_json::Value>,
}

#[derive(Serialize)]
struct Out {
    status: u16,
    body: String,
    #[serde(rename = "contentType")]
    content_type: String,
}

fn main() {
    let mut input = String::new();
    let _ = io::stdin().read_to_string(&mut input);
    let spec: ReqSpec = match serde_json::from_str(&input) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("json error: {e}");
            std::process::exit(1);
        }
    };
    let c = reqwest::blocking::Client::builder().gzip(true).build().expect("client");
    let method = spec.method.clone().unwrap_or_else(|| "GET".to_string());
    let mut req = c.request(method.parse().unwrap_or(reqwest::Method::GET), &spec.url);
    if let Some(h) = spec.headers {
        if let Some(obj) = h.as_object() {
            for (k, v) in obj {
                if let Some(s) = v.as_str() {
                    req = req.header(k, s);
                }
            }
        }
    }
    let resp = match req.send() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let status = resp.status().as_u16();
    let ct = resp.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let bytes = match resp.bytes() {
        Ok(b) => b.to_vec(),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    let body = String::from_utf8_lossy(&bytes).to_string();
    let out = Out { status, body, content_type: ct };
    println!("{}", serde_json::to_string(&out).unwrap());
}
