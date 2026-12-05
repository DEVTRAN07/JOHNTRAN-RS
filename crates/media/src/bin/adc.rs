// Binary adc — tải/lưu code qua paste RIÊNG của bot (server panel).
//   adc get <paste_url>   — GET link paste riêng ({base}/paste/{id})
//   adc upload <code>     — POST text thuần lên {base}/paste
// Base URL: env JOHNTRAN_PASTE_BASE_URL (hoặc PASTE_BASE_URL),
// mặc định http://localhost:8000 (cùng mặc định game.base_url).
use serde::Serialize;
use std::process;

#[derive(Serialize)]
struct Output {
    #[serde(skip_serializing_if = "Option::is_none")]
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    error: Option<String>,
}

fn print<T: Serialize>(val: &T) {
    let s = serde_json::to_string(val).unwrap_or_else(|_| "{}".to_string());
    println!("{s}");
}

fn usage() -> ! {
    eprintln!("Usage: adc get <paste_url> | adc upload <code>");
    process::exit(1);
}

fn paste_base_url() -> String {
    let base = std::env::var("JOHNTRAN_PASTE_BASE_URL")
        .or_else(|_| std::env::var("PASTE_BASE_URL"))
        .unwrap_or_else(|_| "http://localhost:8000".to_string());
    base.trim_end_matches('/').to_string()
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 3 {
        usage();
    }
    match args[1].as_str() {
        "get" => run_get(&args[2]).await,
        "upload" => run_upload(&args[2]).await,
        _ => usage(),
    }
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .user_agent("Mozilla/5.0")
        .timeout(std::time::Duration::from_secs(15))
        .build()
        .unwrap_or_else(|_| reqwest::Client::new())
}

async fn run_get(url: &str) {
    // Chỉ đọc link paste riêng của bot — link tự chứa base nên GET thẳng.
    if !url.contains("/paste/") {
        print(&Output {
            code: None,
            url: None,
            error: Some("Chi ho tro link paste rieng (/paste/...)".to_string()),
        });
        return;
    }
    let client = client();
    match fetch_text(&client, url).await {
        Ok(c) => print(&Output { code: Some(c), url: None, error: None }),
        Err(e) => print(&Output { code: None, url: None, error: Some(e) }),
    }
}

async fn fetch_text(client: &reqwest::Client, url: &str) -> Result<String, String> {
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

async fn run_upload(code: &str) {
    let client = client();
    let base = paste_base_url();
    let resp = client
        .post(format!("{base}/paste"))
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(code.to_string())
        .send()
        .await;

    match resp {
        Ok(r) => {
            if !r.status().is_success() {
                print(&Output {
                    code: None,
                    url: None,
                    error: Some(format!("HTTP {}", r.status())),
                });
                return;
            }
            let v: serde_json::Value = match r.json().await {
                Ok(v) => v,
                Err(_) => {
                    print(&Output {
                        code: None,
                        url: None,
                        error: Some("Invalid response from paste server".to_string()),
                    });
                    return;
                }
            };
            match v.get("url").and_then(|u| u.as_str()) {
                Some(url) if !url.is_empty() => print(&Output {
                    code: None,
                    url: Some(url.to_string()),
                    error: None,
                }),
                _ => print(&Output {
                    code: None,
                    url: None,
                    error: Some("Invalid response from paste server".to_string()),
                }),
            }
        }
        Err(e) => print(&Output { code: None, url: None, error: Some(e.to_string()) }),
    }
}
