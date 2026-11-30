//! Bench đo JsonStore persist (mục 9): seed N thread rồi set() liên tiếp.
//! In: kích thước file, tổng thời gian, mean/p95 mỗi set, số lần nội dung
//! file trên đĩa THẬT SỰ đổi (hash sau mỗi set), p95 get() trong lúc ghi.
//! Chạy: cargo run --offline -p store --example persist_bench -- [Nthread Nset]
//! Không dùng API mới nào (chỉ set/get) nên cùng 1 binary đo được cả
//! TRƯỚC và SAU khi đổi code — chỉ khác số lần ghi đĩa.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn thread_value(seed: u64, n_members: usize) -> String {
    let mut counts = serde_json::Map::new();
    for i in 0..n_members {
        counts.insert(format!("100000000000{i:03}"), serde_json::json!((i as u64) * 3 + seed));
    }
    let v = serde_json::json!({
        "prefix": "/",
        "bot_enabled": true,
        "anti_link": true,
        "anti_spam": false,
        "topchat_date": "2026-11-30",
        "topchat_counts": counts,
    });
    serde_json::to_string(&v).unwrap()
}

fn file_hash(path: &std::path::Path) -> u64 {
    match std::fs::read(path) {
        Ok(bytes) => {
            let mut h = DefaultHasher::new();
            bytes.hash(&mut h);
            h.finish()
        }
        Err(_) => 0,
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 4)]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let n_threads: usize = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(200);
    let n_sets: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(200);
    let path = std::env::temp_dir()
        .join(format!("jt-perf9-bench-{}.json", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let path_s = path.to_string_lossy().to_string();
    let store = Arc::new(store::Store::new_json(&path_s));
    for i in 0..n_threads {
        store
            .set(&format!("g{i}"), &thread_value(1, 50))
            .await
            .unwrap();
    }
    // Đợi mọi ghi debounce (bản SAU) hoàn tất rồi mới đo baseline.
    tokio::time::sleep(Duration::from_millis(3000)).await;
    let file_bytes = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    println!("seed: {n_threads} threads, file={file_bytes} bytes");

    // Reader nền: get() liên tục trong lúc ghi, đo p95/max.
    let max_get_ms: Arc<AtomicU64> = Arc::new(AtomicU64::new(0));
    let get_times: Arc<std::sync::Mutex<Vec<u128>>> =
        Arc::new(std::sync::Mutex::new(Vec::new()));
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let (s2, m2, g2, st2) = (store.clone(), max_get_ms.clone(), get_times.clone(), stop.clone());
    let reader = tokio::spawn(async move {
        while !st2.load(Ordering::Relaxed) {
            let t0 = Instant::now();
            let _ = s2.get("g0").await;
            let ms = t0.elapsed().as_micros();
            m2.fetch_max(ms as u64, Ordering::Relaxed);
            g2.lock().unwrap().push(ms);
            tokio::task::yield_now().await;
        }
    });

    let mut durs: Vec<Duration> = Vec::with_capacity(n_sets);
    let mut disk_changes = 0u64;
    let mut last_hash = file_hash(&path);
    let t0 = Instant::now();
    for i in 0..n_sets {
        let key = format!("g{}", i % n_threads);
        let s = Instant::now();
        store.set(&key, &thread_value(2 + i as u64, 50)).await.unwrap();
        durs.push(s.elapsed());
        let h = file_hash(&path);
        if h != last_hash {
            disk_changes += 1;
            last_hash = h;
        }
    }
    let total = t0.elapsed();
    stop.store(true, Ordering::Relaxed);
    let _ = reader.await;
    // Đợi flush debounce cuối (bản SAU) rồi đếm lần đổi cuối.
    tokio::time::sleep(Duration::from_millis(3000)).await;
    let h = file_hash(&path);
    if h != last_hash {
        disk_changes += 1;
    }
    durs.sort();
    let mean = durs.iter().sum::<Duration>() / (durs.len() as u32);
    let p95 = durs[(durs.len() as f64 * 0.95) as usize];
    let p50 = durs[durs.len() / 2];
    let mut gets = get_times.lock().unwrap().clone();
    gets.sort_unstable();
    let get_p95 = gets.get((gets.len() as f64 * 0.95) as usize).copied().unwrap_or(0);
    let get_max = max_get_ms.load(Ordering::Relaxed);
    println!("sets: {n_sets} in {total:?} (mean {mean:?}, p50 {p50:?}, p95 {p95:?})");
    println!("writes/giay: {:.1}", n_sets as f64 / total.as_secs_f64());
    println!("disk_content_changes: {disk_changes} / {n_sets} sets (1.0 = moi set ghi 1 lan)");
    println!("get() trong luc ghi: n={} p95={}us max={}us", gets.len(), get_p95, get_max);
    let _ = std::fs::remove_file(&path);
}
