//! Semaphore giới hạn số render Canvas chạy đồng thời (mục 6, 2026-11-30).
//!
//! Vấn đề: mọi lệnh vẽ thẻ đều chạy qua `tokio::task::spawn_blocking`
//! (blocking pool mặc định tới 512 thread) mà không có giới hạn nào —
//! N lệnh /menu đồng thời = N render tiny-skia + JPEG encode chạy cùng
//! lúc, oversubscribe CPU (VM 1.5 CPU, máy Mac user nhiều nhân hơn),
//! tranh cache + giữ mỗi render 1 pixmap ~MB trong RAM.
//!
//! Cách sửa: 1 semaphore đếm (std-only, không thêm dep) đặt ở điểm choke
//! chung — `render::dispatch_with_format` (mọi `render_png`/`render_jpeg`),
//! `render::render_media_gif` (GIF 40 frame) và
//! `style_picker::{render_style_picker_jpeg, render_style_picker_png}`
//! (đường /style gọi trực tiếp, không qua dispatch). Số permit =
//! `std::thread::available_parallelism()` lúc chạy (KHÔNG hardcode —
//! VM ít nhân, máy Mac nhiều nhân tự lấy đúng); override bằng env
//! `JT_RENDER_PARALLELISM` (>= 1) khi cần tuning/test.
//!
//! Tái nhập (reentrant) theo thread: `render_style_picker` vẽ thumbnail
//! mẫu bằng `render::dispatch` NGAY TRONG lúc nó đã giữ 1 permit (qua
//! `render_style_picker_jpeg`) — acquire lồng trên cùng thread phải cho
//! qua luôn, không chờ permit thứ 2 (không thì deadlock khi hết permit).
//! Đếm bằng thread_local depth; chỉ lần acquire ngoài cùng mới chiếm
//! permit thật và mới tính vào `in_flight`/`peak`.
//!
//! Chặn (blocking) là đúng chỗ: mọi đường nóng đã chạy trong
//! `spawn_blocking`; 2 đường nền gọi `render_jpeg` trực tiếp trên task
//! tokio (`send_rank_levelup`, welcome/goodbye) chỉ park ngắn khi tranh
//! chấp — không spin CPU. Không dùng `tokio::sync::Semaphore` vì render
//! là hàm sync, không có runtime async bên trong.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};

/// Tên env override số render đồng thời (xem module docs).
pub const RENDER_PARALLELISM_ENV: &str = "JT_RENDER_PARALLELISM";

/// Số permit mặc định khi không đọc được parallelism (hiếm: chỉ khi
/// `available_parallelism()` lỗi — Linux/macOS thực tế không lỗi).
const FALLBACK_PERMITS: usize = 4;

fn parse_override(raw: &str) -> Option<usize> {
    raw.trim().parse::<usize>().ok().filter(|&n| n >= 1)
}

/// Số render đồng thời cho phép (đọc 1 lần, cache bằng OnceLock).
pub fn permits() -> usize {
    static PERMITS: OnceLock<usize> = OnceLock::new();
    *PERMITS.get_or_init(|| {
        if let Ok(raw) = std::env::var(RENDER_PARALLELISM_ENV) {
            if let Some(n) = parse_override(&raw) {
                return n;
            }
        }
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(FALLBACK_PERMITS)
    })
}

/// Semaphore đếm std-only (Mutex + Condvar). Bản global dùng
/// `permits()`; test tạo instance riêng (permits nhỏ) để đo giới hạn
/// mà không phụ thuộc trạng thái global của các test chạy song song.
pub(crate) struct RenderSemaphore {
    /// Giữ để API quan sát `permits()` còn đọc được (live-test/tuning);
    /// không dùng trong đường nóng (số permit thật nằm trong `available`).
    #[allow(dead_code)]
    permits: usize,
    /// Số permit còn trống.
    available: Mutex<usize>,
    /// Báo khi có permit được trả lại.
    condvar: Condvar,
    /// Số render đang giữ permit thật trên instance này.
    in_flight: AtomicUsize,
    /// Đỉnh `in_flight` từng đạt trên instance này.
    peak: AtomicUsize,
}

impl RenderSemaphore {
    pub(crate) fn new(permits: usize) -> Self {
        Self {
            permits: permits.max(1),
            available: Mutex::new(permits.max(1)),
            condvar: Condvar::new(),
            in_flight: AtomicUsize::new(0),
            peak: AtomicUsize::new(0),
        }
    }

    /// API quan sát (live-test/tuning) — chưa có caller trong code.
    #[allow(dead_code)]
    pub(crate) fn permits(&self) -> usize {
        self.permits
    }

    /// Số render đang giữ permit thật lúc gọi.
    pub(crate) fn in_flight(&self) -> usize {
        self.in_flight.load(Ordering::SeqCst)
    }

    /// Đỉnh số render chạy cùng lúc từng đạt trên instance này.
    pub(crate) fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    /// API quan sát (live-test/tuning) — chưa có caller trong code.
    #[cfg(test)]
    #[allow(dead_code)]
    pub(crate) fn reset_peak(&self) {
        self.peak.store(0, Ordering::SeqCst);
    }

    /// Chờ tới khi có permit trống rồi chiếm 1 (chặn thread gọi —
    /// caller phải ở blocking pool / thread nền, không phải async
    /// worker đang giữ việc khác). Acquire lồng trên cùng thread cho
    /// qua ngay (xem module docs — chỉ đúng khi 1 instance duy nhất
    /// được dùng trên thread đó, đúng với bản global trong production).
    pub(crate) fn acquire(&self) -> RenderPermit<'_> {
        let nested = DEPTH.with(|d| {
            let depth = d.get();
            if depth > 0 {
                d.set(depth + 1);
                true
            } else {
                false
            }
        });
        if nested {
            return RenderPermit { sem: self, real: false };
        }
        // Lần ngoài cùng: chiếm permit thật. DEPTH chỉ tăng SAU khi có
        // permit — nếu 2 thread cùng chờ, chỉ thread lấy được permit mới
        // tăng DEPTH, thread kia vẫn ở 0 nên lần acquire sau không bị
        // tính nhầm là lồng.
        let mut avail = self.available.lock().unwrap_or_else(|e| e.into_inner());
        while *avail == 0 {
            avail = self.condvar.wait(avail).unwrap_or_else(|e| e.into_inner());
        }
        *avail -= 1;
        drop(avail);
        DEPTH.with(|d| d.set(1));
        let cur = self.in_flight.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(cur, Ordering::SeqCst);
        RenderPermit { sem: self, real: true }
    }
}

thread_local! {
    /// Số lần acquire lồng trên thread hiện tại (0 = chưa giữ permit).
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Instance global — mọi render trong production qua đây.
fn global() -> &'static RenderSemaphore {
    static GLOBAL: OnceLock<RenderSemaphore> = OnceLock::new();
    GLOBAL.get_or_init(|| RenderSemaphore::new(permits()))
}

/// Số render đang giữ permit (global) lúc gọi.
pub fn in_flight() -> usize {
    global().in_flight()
}

/// Đỉnh số render chạy cùng lúc từng đạt (global).
pub fn peak_in_flight() -> usize {
    global().peak()
}

/// 1 permit render. Drop = trả permit (kể cả khi render panic).
/// Acquire lồng trên cùng thread trả guard rỗng (không chiếm permit).
pub(crate) struct RenderPermit<'a> {
    sem: &'a RenderSemaphore,
    /// true = permit thật, drop phải trả lại + giảm DEPTH.
    real: bool,
}

impl Drop for RenderPermit<'_> {
    fn drop(&mut self) {
        // Mọi guard (thật hay lồng) đều giảm DEPTH — nếu guard lồng
        // không giảm thì DEPTH kẹt > 0 và mọi acquire sau trên thread
        // này (blocking pool tái dùng thread) đều bị tính nhầm là lồng,
        // semaphore coi như không tồn tại.
        DEPTH.with(|d| d.set(d.get().saturating_sub(1)));
        if !self.real {
            return;
        }
        self.sem.in_flight.fetch_sub(1, Ordering::SeqCst);
        let mut avail = self.sem.available.lock().unwrap_or_else(|e| e.into_inner());
        *avail += 1;
        drop(avail);
        self.sem.condvar.notify_one();
    }
}

/// Chờ tới khi có permit trống rồi chiếm 1 (bản global).
pub(crate) fn acquire() -> RenderPermit<'static> {
    global().acquire()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_override_chi_nhan_so_nguyen_duong() {
        assert_eq!(parse_override("1"), Some(1));
        assert_eq!(parse_override(" 8 "), Some(8));
        assert_eq!(parse_override("0"), None);
        assert_eq!(parse_override("-2"), None);
        assert_eq!(parse_override("abc"), None);
        assert_eq!(parse_override(""), None);
    }

    #[test]
    fn permits_luon_lon_hon_0() {
        assert!(permits() >= 1, "permits phải >= 1, thực tế {}", permits());
        let par = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(FALLBACK_PERMITS);
        // Không có env override trong test này thì permits == parallelism.
        if std::env::var(RENDER_PARALLELISM_ENV).is_err() {
            assert_eq!(permits(), par);
        }
    }

    #[test]
    fn acquire_long_tren_cung_thread_khong_chiem_them_permit() {
        // Instance riêng (permits=2): đo chính xác, không nhiễu từ
        // các test render chạy song song trên instance global.
        let sem = RenderSemaphore::new(2);
        let outer = sem.acquire();
        assert_eq!(sem.in_flight(), 1);
        {
            let inner = sem.acquire();
            assert_eq!(sem.in_flight(), 1, "acquire lồng không tăng in_flight");
            drop(inner);
            assert_eq!(sem.in_flight(), 1, "drop lồng không giảm in_flight");
        }
        drop(outer);
        assert_eq!(sem.in_flight(), 0);
        // DEPTH phải về 0 sau khi guard ngoài drop — acquire tiếp theo
        // trên cùng thread phải là acquire thật, không bị tính là lồng.
        let again = sem.acquire();
        assert_eq!(sem.in_flight(), 1, "DEPTH kẹt: acquire sau bị tính lồng");
        drop(again);
        assert_eq!(sem.in_flight(), 0);
    }

    #[test]
    fn gioi_han_duoc_giu_duoi_tai_song_song() {
        // Instance riêng permits=2, 8 thread cùng acquire: peak không
        // vượt 2; thread nào cũng lấy được permit (không deadlock).
        let sem = std::sync::Arc::new(RenderSemaphore::new(2));
        let n = 8;
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(n));
        let mut hs = Vec::new();
        for _ in 0..n {
            let s = sem.clone();
            let b = barrier.clone();
            hs.push(std::thread::spawn(move || {
                b.wait();
                let _p = s.acquire();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }));
        }
        for h in hs {
            h.join().expect("thread acquire");
        }
        assert_eq!(sem.in_flight(), 0, "mọi permit phải được trả sau join");
        assert_eq!(
            sem.peak(),
            2,
            "peak phải chạm đúng 2 (permits) khi 8 thread tranh nhau"
        );
    }
}
