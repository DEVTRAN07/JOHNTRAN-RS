//! TTS: `POST /tts` — dùng lệnh `say` có sẵn của macOS (máy chủ là Mac).
//! `say` không có (VD: chạy trên Linux) thì 501, không thêm binary TTS mới.
//! Text truyền qua argv (không qua shell), giới hạn 2000 ký tự.

use std::path::PathBuf;
use std::time::Duration;

/// true nếu lệnh `say` chạy được (kiểm tra nhanh bằng `say -v '?'`).
pub async fn say_available() -> bool {
    tokio::process::Command::new("say")
        .arg("-v")
        .arg("?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .await
        .map(|s| s.success())
        .unwrap_or(false)
}

fn tmp_aiff_path() -> PathBuf {
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("jt-api-tts-{n}-{}.aiff", std::process::id()))
}

/// Đọc giọng nói thành AIFF. Err(String) là thông báo để trả 501/500.
pub async fn synthesize(
    text: &str,
    voice: Option<&str>,
    rate: Option<u32>,
) -> Result<Vec<u8>, String> {
    if text.chars().count() > 2000 {
        return Err("text quá dài (tối đa 2000 ký tự)".to_string());
    }
    let out = tmp_aiff_path();
    let mut cmd = tokio::process::Command::new("say");
    cmd.arg("-o").arg(&out);
    if let Some(v) = voice.filter(|v| !v.is_empty()) {
        cmd.arg("-v").arg(v);
    }
    if let Some(r) = rate {
        cmd.arg("-r").arg(r.to_string());
    }
    cmd.arg(text);
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let status = tokio::time::timeout(Duration::from_secs(60), cmd.status()).await;
    let status = match status {
        Ok(Ok(s)) => s,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(
                "tts_unavailable: lệnh `say` không có trên máy này (chỉ macOS có sẵn); \
                 service đang chạy trên Linux nên /tts trả 501"
                    .to_string(),
            );
        }
        Ok(Err(e)) => return Err(format!("không chạy được `say`: {e}")),
        Err(_) => {
            let _ = tokio::fs::remove_file(&out).await;
            return Err("`say` chạy quá 60s".to_string());
        }
    };
    if !status.success() {
        let _ = tokio::fs::remove_file(&out).await;
        return Err(format!("`say` lỗi, exit {status}"));
    }
    let bytes = tokio::fs::read(&out)
        .await
        .map_err(|e| format!("không đọc được file audio: {e}"))?;
    let _ = tokio::fs::remove_file(&out).await;
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Trên Linux VM `say` không có -> synthesize phải trả lỗi rõ ràng,
    /// không panic, không treo.
    #[tokio::test]
    async fn say_vang_mat_tra_loi_ro() {
        let r = synthesize("xin chào", None, None).await;
        assert!(r.is_err());
        let e = r.unwrap_err();
        assert!(e.contains("say"), "loi phai nhac toi say: {e}");
    }
}
