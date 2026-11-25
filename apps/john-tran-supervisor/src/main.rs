//! Binary supervisor cho JOHNTRAN-JS — logic nằm trong lib (xem docs ở đó).
//!
//! Cách chạy:
//!   cargo run -p john-tran-supervisor -- /path/to/repo
//!   JT_REPO_DIR=/path/to/repo john-tran-supervisor
//!   JT_BOT_BIN=/path/to/john-tran john-tran-supervisor
//!
//! Supervisor chạy `john-tran` làm tiến trình con, khởi động lại khi
//! bot thoát code 2, `git pull` + build lại khi bot thoát code 3
//! (lệnh /update), thoát theo bot với các mã khác. Log ra stdout.

use john_tran_supervisor::{run, SupervisorConfig};

#[tokio::main]
async fn main() {
    let cfg = SupervisorConfig::from_env();
    let code = run(&cfg).await;
    std::process::exit(code);
}
