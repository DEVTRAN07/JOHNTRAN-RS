//! jt-api — service API riêng của JOHNTRAN-RS.
//! Chạy: `JT_API_PORT=8001 cargo run -p jt-api --release`
//! (xem apps/jt-api/README.md để biết env + cách trỏ bot vào).

#[tokio::main]
async fn main() {
    let cfg = jt_api::Config::from_env();
    let state = jt_api::AppState::new(cfg);
    if let Err(e) = jt_api::serve(state).await {
        eprintln!("[jt-api] không bind được cổng: {e}");
        std::process::exit(1);
    }
}
