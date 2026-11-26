// Media qua ffmpeg — tách từ binary media cũ (phần Spec + run;
// phần main đọc argv giữ ở src/bin/media.rs).
// Lưu ý hiệu năng: run() spawn ffmpeg đồng bộ (std::process::Command).
// Đây là I/O chậm — caller phải chạy trong task riêng, không chặn
// đường trả lời (xem docs/ARCHITECTURE.md mục Hiệu năng).

use serde::Deserialize;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Chạy 1 lệnh ffmpeg/ffprobe với timeout: spawn + poll `try_wait`,
/// quá hạn thì kill rồi báo lỗi. Trước đây `.output()` đợi vô hạn —
/// input hỏng làm ffmpeg treo thì caller treo theo.
fn run_with_timeout(cmd: &mut Command, timeout: Duration) -> Result<std::process::Output, String> {
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("ffmpeg spawn: {e}"))?;
    let start = Instant::now();
    loop {
        match child.try_wait().map_err(|e| format!("ffmpeg wait: {e}"))? {
            Some(_) => break,
            None => {
                if start.elapsed() > timeout {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("ffmpeg timeout sau {}s", timeout.as_secs()));
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
    child
        .wait_with_output()
        .map_err(|e| format!("ffmpeg wait: {e}"))
}

#[derive(Deserialize)]
pub struct Spec {
    pub op: String,
    #[serde(default)]
    pub input: String,
    #[serde(default)]
    pub output: String,
    #[serde(default)]
    pub duration: f64,
    #[serde(default)]
    pub is_still: bool,
    #[serde(default)]
    pub time: f64,
}

fn ffmpeg_path() -> String {
    std::env::var("FFMPEG_PATH").unwrap_or_else(|_| "ffmpeg".to_string())
}

pub fn run(spec: &Spec) -> Result<String, String> {
    let ffmpeg = ffmpeg_path();
    match spec.op.as_str() {
        "convert_framed" => {
            let frame = std::path::PathBuf::from(std::env::current_dir().unwrap_or_default()).join("khung-stk/hoa-anh-dao.png");
            let frame_str = frame.to_string_lossy().to_string();
            let out = run_with_timeout(Command::new(&ffmpeg)
                .args(["-y", "-i", &spec.input, "-i", &frame_str])
                .args(["-filter_complex",
                    "[0:v]fps=15,scale=360:360:force_original_aspect_ratio=increase:flags=lanczos,crop=360:360,format=rgba,geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*if(lte(hypot(X-179.5,Y-179.5),180),1,0)'[circle];\
                     [1:v]scale=480:480:flags=lanczos,format=rgba,geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*if(gt(hypot(X-239.5,Y-239.5),180),1,0)'[frame];\
                     [frame][circle]overlay=60:60:shortest=1,scale=480:480:flags=lanczos,format=rgba[framed]"])
                .args(["-map", "[framed]", "-vcodec", "libwebp", "-loop", "0", "-q:v", "65", &spec.output]),
                Duration::from_secs(120))?;
            if out.status.success() {
                Ok(format!(r#"{{"ok":true,"path":"{}"}}"#, spec.output))
            } else {
                Ok(format!(r#"{{"ok":false,"error":"{}"}}"#, String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()))
            }
        }
        "convert_static" => {
            let out = run_with_timeout(Command::new(&ffmpeg)
                .args(["-y", "-loop", "1", "-i", &spec.input, "-t", "2.5"])
                .args(["-filter_complex",
                    "scale=480:480:force_original_aspect_ratio=increase:flags=lanczos,crop=480:480[content];\
                     [content]geq=r='r(X,Y)':g='g(X,Y)':b='b(X,Y)':a='alpha(X,Y)*if(lte(hypot(X-239.5,Y-239.5),240),1,0)'"])
                .args(["-vcodec", "libwebp", "-loop", "0", &spec.output]),
                Duration::from_secs(120))?;
            if out.status.success() {
                Ok(format!(r#"{{"ok":true,"path":"{}"}}"#, spec.output))
            } else {
                Ok(format!(r#"{{"ok":false,"error":"{}"}}"#, String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()))
            }
        }
        "probe" => {
            let out = run_with_timeout(Command::new("ffprobe")
                .args(["-v", "json", "-show_format", "-show_streams", &spec.input]),
                Duration::from_secs(30))?;
            if out.status.success() {
                Ok(String::from_utf8_lossy(&out.stdout).to_string())
            } else {
                Ok(format!(r#"{{"ok":false,"error":"{}"}}"#, String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()))
            }
        }
        "thumbnail" => {
            let out = run_with_timeout(Command::new(&ffmpeg)
                .args(["-y", "-i", &spec.input, "-ss", &format!("{}", spec.time), "-vframes", "1", &spec.output]),
                Duration::from_secs(30))?;
            if out.status.success() {
                Ok(format!(r#"{{"ok":true,"path":"{}"}}"#, spec.output))
            } else {
                Ok(format!(r#"{{"ok":false,"error":"{}"}}"#, String::from_utf8_lossy(&out.stderr).chars().take(200).collect::<String>()))
            }
        }
        _ => Ok(format!(r#"{{"ok":false,"error":"unknown op: {}"}}"#, spec.op)),
    }
}
