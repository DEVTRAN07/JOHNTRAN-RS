// Binary `media` — wrapper mỏng gọi jt_media::media::run.
// Giữ nguyên giao diện cũ: argv[1] là JSON spec, in JSON kết quả ra stdout.
use jt_media::media;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.len() < 2 {
        eprintln!("usage: media '<json_spec>'");
        std::process::exit(1);
    }
    let spec: media::Spec = match serde_json::from_str(&args[1]) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("json parse error: {e}");
            std::process::exit(1);
        }
    };
    match media::run(&spec) {
        Ok(json) => println!("{json}"),
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    }
}
