// Binary `image-proc` — wrapper mỏng gọi jt_media::image_proc::process.
// Giữ nguyên giao diện cũ: image-proc <image_path> <json_spec>, PNG ra stdout.
// Lỗi in ra stderr rồi exit(1) như bản cũ.
use jt_media::image_proc;
use std::io::Write;

fn fail(msg: &str) -> ! {
    eprintln!("{msg}");
    std::process::exit(1);
}

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| {
        fail("usage: image-proc <image_path> <json_spec>")
    });
    let spec_json = std::env::args().nth(2).unwrap_or_else(|| {
        fail("usage: image-proc <image_path> <json_spec>")
    });
    match image_proc::process(&path, &spec_json) {
        Ok(buf) => {
            std::io::stdout().write_all(&buf).unwrap_or_else(|e| fail(&format!("stdout write error: {e}")));
        }
        Err(e) => fail(&e),
    }
}
