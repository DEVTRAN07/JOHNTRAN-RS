use std::thread;

const JS_MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

fn normalize_cpu_count(value: f64) -> u64 {
    if !value.is_finite() || value < 1.0 {
        return 1;
    }
    value.floor().min(1_000_000.0) as u64
}

fn bounded_integer(value: f64, fallback: u32, min: u32, max: u32) -> u32 {
    if !value.is_finite()
        || value.fract() != 0.0
        || value < min as f64
        || value > JS_MAX_SAFE_INTEGER
    {
        return fallback;
    }
    (value as u64).min(max as u64).max(min as u64) as u32
}

pub(super) fn get_available_cpu_count() -> u32 {
    thread::available_parallelism()
        .map(|count| count.get().min(u32::MAX as usize) as u32)
        .unwrap_or(1)
        .max(1)
}

pub(super) fn resolve_ffmpeg_threads(requested: f64, cpu_count: f64) -> u32 {
    let requested = bounded_integer(requested, 1, 1, 4);
    let cpus = normalize_cpu_count(cpu_count);
    // Keep one logical CPU available for the Zalo listener and command loop.
    let safe_maximum = 4_u64.min(cpus.saturating_sub(1)).max(1) as u32;
    requested.min(safe_maximum)
}

pub(super) fn resolve_global_job_concurrency(cpu_count: f64) -> u32 {
    let cpus = normalize_cpu_count(cpu_count);
    4_u64.min(cpus.saturating_sub(1)).max(1) as u32
}

pub(super) fn resolve_heavy_media_concurrency(cpu_count: f64) -> u32 {
    if normalize_cpu_count(cpu_count) <= 2 { 1 } else { 2 }
}

pub(super) fn resolve_worker_pool_size(requested: f64, cpu_count: f64) -> u32 {
    let requested = bounded_integer(requested, 1, 1, 16);
    requested.min(resolve_global_job_concurrency(cpu_count)).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ffmpeg_threads_respect_the_cpu_headroom_and_legacy_caps() {
        assert_eq!(resolve_ffmpeg_threads(1.0, 1.0), 1);
        assert_eq!(resolve_ffmpeg_threads(4.0, 2.0), 1);
        assert_eq!(resolve_ffmpeg_threads(4.0, 3.0), 2);
        assert_eq!(resolve_ffmpeg_threads(4.0, 8.0), 4);
        assert_eq!(resolve_ffmpeg_threads(99.0, 3.0), 2);
        assert_eq!(resolve_ffmpeg_threads(f64::NAN, 8.0), 1);
        assert_eq!(resolve_ffmpeg_threads(1.5, 8.0), 1);
    }

    #[test]
    fn global_queue_concurrency_keeps_a_cpu_available_and_is_capped() {
        assert_eq!(resolve_global_job_concurrency(1.0), 1);
        assert_eq!(resolve_global_job_concurrency(2.0), 1);
        assert_eq!(resolve_global_job_concurrency(3.0), 2);
        assert_eq!(resolve_global_job_concurrency(5.0), 4);
        assert_eq!(resolve_global_job_concurrency(16.0), 4);
    }

    #[test]
    fn heavy_media_concurrency_is_conservative_on_small_hosts() {
        assert_eq!(resolve_heavy_media_concurrency(1.0), 1);
        assert_eq!(resolve_heavy_media_concurrency(2.0), 1);
        assert_eq!(resolve_heavy_media_concurrency(3.0), 2);
        assert_eq!(resolve_heavy_media_concurrency(8.0), 2);
    }

    #[test]
    fn worker_pool_size_obeys_request_and_global_limits() {
        assert_eq!(resolve_worker_pool_size(4.0, 1.0), 1);
        assert_eq!(resolve_worker_pool_size(2.0, 4.0), 2);
        assert_eq!(resolve_worker_pool_size(16.0, 8.0), 4);
        assert_eq!(resolve_worker_pool_size(0.0, 8.0), 1);
        assert_eq!(resolve_worker_pool_size(1.5, 8.0), 1);
    }

    #[test]
    fn available_cpu_count_is_never_zero() {
        assert!(get_available_cpu_count() >= 1);
    }
}
