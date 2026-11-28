//! Supervisor cho bot JOHNTRAN-RS (thuần Rust).
//!
//! Chạy `john-tran` làm tiến trình con và giám sát mã thoát của nó:
//! - exit **2** → khởi động lại bot (lệnh `/restart`, listen loop
//!   fail sau 3 lần — xem `apps/john-tran/src/main.rs`).
//! - exit **3** → bot vừa ghi `data/update-request.json` (lệnh `/update`):
//!   supervisor chạy `git pull` (+ `cargo build --release` nếu code đổi,
//!   vì Rust là binary biên dịch — không build thì bot khởi động lại
//!   vẫn chạy code cũ), ghi kết quả vào `data/update-result.json` đúng
//!   shape JS `completeUpdate` (`core/runtime/updateReport.js`), rồi
//!   khởi động lại bot. Kết quả `success` chỉ được ghi SAU KHI build
//!   xong; build thất bại thì ghi `failed` để nhóm không nhận tin
//!   "cập nhật thành công" trong khi bot vẫn chạy binary cũ.
//! - bot chết vì panic (exit **101**, 134, 137, 139) hoặc bị kill bởi
//!   signal (không có exit code) → khởi động lại, có backoff (xem
//!   `RestartBackoff`): bot không tự nằm im, cũng không restart
//!   liên tục vô hạn khi chết ngay sau khi lên.
//! - exit khác (0, 1, ...) → supervisor thoát theo cùng mã, log lý do.
//!
//! Khi bot chết ngay sau khi lên (< 5s), mỗi lần restart liên tiếp
//! chờ lâu hơn: 5s → 10s → 20s → 40s → tối đa 60s; bot sống ≥ 5s
//! thì đếm lại từ đầu.
//!
//! Supervisor KHÔNG tự gửi tin Zalo — kênh báo cáo duy nhất là file
//! `data/update-result.json`. Bot đọc file này khi khởi động lại và báo
//! kết quả về nhóm (phần bot-side CHƯA có trong code Rust — điểm tích
//! hợp để main chat quyết; xem báo cáo).
//!
//! Biến môi trường:
//! - `REPO_DIR` — thư mục repo (mặc định: thư mục làm việc hiện tại;
//!   tham số dòng lệnh đầu tiên cũng được nhận làm repo dir).
//! - `BOT_BIN` — đường dẫn binary bot (mặc định: `../johntran-target/release/john-tran`,
//!   rồi `../johntran-target/debug/john-tran`, rồi `target/release/john-tran`
//!   (cũ, để tương thích), rồi `john-tran` trên PATH).
//! - `BOT_ARGS` — tham số thêm cho bot, tách bằng khoảng trắng.
//! - `GIT_BIN` (mặc định `git`), `CARGO_BIN` (mặc định `cargo`).
//! - `SUPERVISOR_PULL_TIMEOUT_SECS` (mặc định 120),
//!   `SUPERVISOR_BUILD_TIMEOUT_SECS` (mặc định 600).
//!
//! Thư mục build mặc định là `../johntran-target` cạnh repo (theo
//! `.cargo/config.toml` ở gốc repo) để repo không phình to vì `target/`.
//!
//! Supervisor đặt `UPDATE_SUPERVISOR=1` cho tiến trình con để lệnh
//! `/update` của bot được phép chạy (router kiểm tra biến này + `.git`).
//! LƯU Ý: supervisor chỉ có ý nghĩa ở deployment git-clone (VPS/máy
//! local). Trên Docker/Render, runtime image không có git/cargo nên
//! `/update` đã bị router từ chối vì không có `.git`.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::process::Command;

// ---------------------------------------------------------------------------
// Thời gian / log
// ---------------------------------------------------------------------------

/// Mili-giây hiện tại (epoch Unix).
pub fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Đổi số ngày kể từ epoch thành (năm, tháng, ngày) — thuật toán
/// civil-from-days của Howard Hinnant, không cần chrono.
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// Timestamp log dạng `2026-11-25 15:50:01 +07`.
/// Múi giờ Asia/Ho_Chi_Minh cố định +07:00, không có DST.
pub fn format_timestamp(millis: u64) -> String {
    let secs = millis / 1000 + 7 * 3600;
    let days = (secs / 86_400) as i64;
    let tod = secs % 86_400;
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02} +07",
        tod / 3600,
        (tod % 3600) / 60,
        tod % 60
    )
}

/// In 1 dòng log ra stdout, kèm timestamp.
pub fn log_line(msg: &str) {
    println!("[{}] [supervisor] {}", format_timestamp(now_millis()), msg);
}

// ---------------------------------------------------------------------------
// update-request.json / update-result.json (khớp JS core/runtime/updateReport)
// ---------------------------------------------------------------------------

pub const REQUEST_FILE: &str = "data/update-request.json";
pub const RESULT_FILE: &str = "data/update-result.json";

/// Yêu cầu cập nhật do bot ghi trước khi thoát code 3.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRequest {
    pub id: String,
    #[serde(rename = "botName")]
    pub bot_name: String,
    #[serde(rename = "threadId")]
    pub thread_id: String,
    #[serde(rename = "threadType")]
    pub thread_type: i64,
    #[serde(rename = "createdAt")]
    pub created_at: u64,
}

/// Kết quả cập nhật để bot đọc khi khởi động lại và báo về nhóm.
/// Field giữ đúng tên/shape JS `completeUpdate` (botName, threadId...).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateResult {
    pub id: String,
    #[serde(rename = "botName")]
    pub bot_name: String,
    #[serde(rename = "threadId")]
    pub thread_id: String,
    #[serde(rename = "threadType")]
    pub thread_type: i64,
    #[serde(rename = "createdAt")]
    pub created_at: u64,
    /// "success" | "failed"
    pub status: String,
    pub updated: bool,
    #[serde(rename = "oldSha")]
    pub old_sha: String,
    #[serde(rename = "newSha")]
    pub new_sha: String,
    #[serde(rename = "changedFiles")]
    pub changed_files: usize,
    /// Lỗi, cắt tối đa 700 ký tự như JS.
    pub error: String,
    /// Ghi chú thêm cho nhóm (vd supervisor đã tự bỏ thay đổi local
    /// ở Cargo.lock trước khi pull). Field mới ngoài shape JS —
    /// có default để file kết quả cũ (không có field) vẫn đọc được.
    #[serde(default)]
    pub note: String,
    #[serde(rename = "completedAt")]
    pub completed_at: u64,
}

pub fn request_path(repo_dir: &Path) -> PathBuf {
    repo_dir.join(REQUEST_FILE)
}

pub fn result_path(repo_dir: &Path) -> PathBuf {
    repo_dir.join(RESULT_FILE)
}

/// Đọc request; None nếu file không có / JSON hỏng / thiếu field.
pub fn read_update_request(repo_dir: &Path) -> Option<UpdateRequest> {
    let text = std::fs::read_to_string(request_path(repo_dir)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Ghi result (atomic: file tạm + rename) rồi xóa request cùng id.
pub fn write_update_result(repo_dir: &Path, result: &UpdateResult) -> std::io::Result<()> {
    let data = repo_dir.join("data");
    std::fs::create_dir_all(&data)?;
    let text = serde_json::to_string_pretty(result)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = data.join(format!(".update-result.{}.tmp", std::process::id()));
    std::fs::write(&tmp, format!("{text}\n"))?;
    std::fs::rename(&tmp, result_path(repo_dir))?;
    // Xóa request cùng id (khớp JS completeUpdate).
    if let Some(cur) = read_update_request(repo_dir) {
        if cur.id == result.id {
            let _ = std::fs::remove_file(request_path(repo_dir));
        }
    }
    Ok(())
}

/// Rút gọn SHA còn 7 ký tự đầu; rỗng/sai định dạng → "unknown".
pub fn short_sha(sha: &str) -> String {
    let hash = sha.trim();
    if hash.len() >= 7 && hash.chars().take(7).all(|c| c.is_ascii_hexdigit()) {
        hash[..7].to_string()
    } else {
        "unknown".to_string()
    }
}

/// Lấy tối đa `max_chars` ký tự CUỐI của chuỗi (để log lỗi gọn).
fn last_chars(s: &str, max_chars: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        s.chars().skip(s.chars().count() - max_chars).collect()
    }
}

// ---------------------------------------------------------------------------
// Quyết định sau khi bot thoát
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitAction {
    /// Khởi động lại bot (exit 2: /restart, listen loop fail; hoặc
    /// panic/signal — xem `decide_after_exit`). Có backoff khi bot
    /// chết ngay sau khi lên (xem `RestartBackoff`).
    Restart,
    /// Cập nhật: git pull (+ build lại nếu code đổi) rồi khởi động lại.
    Update,
    /// Supervisor thoát theo cùng mã.
    Exit(i32),
}

/// Ánh xạ mã thoát của bot sang hành động của supervisor.
///
/// - 2 → Restart, 3 → Update, 0 và các mã khác → Exit theo mã đó.
/// - Panic / chết vì signal thường gặp → Restart (có backoff), để
///   bot tự lên lại thay vì nằm im chờ người khởi động tay:
///   101 = panic Rust, 134 = SIGABRT, 137 = SIGKILL (OOM-kill),
///   139 = SIGSEGV; không có exit code = bị kill bởi signal.
pub fn decide_after_exit(status: &ExitStatus) -> ExitAction {
    match status.code() {
        Some(2) => ExitAction::Restart,
        Some(3) => ExitAction::Update,
        Some(101) | Some(134) | Some(137) | Some(139) => ExitAction::Restart,
        Some(code) => ExitAction::Exit(code),
        // Bị kill bởi signal (không có exit code) → khởi động lại
        // (có backoff), không thoát supervisor theo.
        None => ExitAction::Restart,
    }
}

/// Backoff cho vòng restart: bot chết ngay sau khi lên (< 5s) thì
/// mỗi lần restart liên tiếp chờ lâu hơn — 5s, 10s, 20s, 40s, rồi
/// tối đa 60s — tránh vòng lặp restart tức thì spam log/CPU khi
/// config/account hỏng. Bot sống ≥ 5s thì đếm lại từ đầu.
#[derive(Debug, Clone, Copy, Default)]
pub struct RestartBackoff {
    consecutive_quick: u32,
}

/// Bot được coi là "chết ngay sau khi lên" nếu sống dưới ngưỡng này.
pub const QUICK_DEATH_THRESHOLD: Duration = Duration::from_secs(5);
/// Thời gian chờ đầu tiên sau 1 lần chết nhanh.
pub const BACKOFF_BASE: Duration = Duration::from_secs(5);
/// Thời gian chờ tối đa giữa 2 lần restart.
pub const BACKOFF_MAX: Duration = Duration::from_secs(60);

/// Thời gian chờ sau lần chết nhanh thứ `n` (n ≥ 1): 5s, 10s, 20s,
/// 40s, rồi giữ ở 60s.
pub fn backoff_delay(n: u32) -> Duration {
    if n == 0 {
        return Duration::ZERO;
    }
    let shift = (n - 1).min(4);
    let secs = BACKOFF_BASE.as_secs() << shift;
    Duration::from_secs(secs.min(BACKOFF_MAX.as_secs()))
}

impl RestartBackoff {
    pub fn new() -> Self {
        Self::default()
    }

    /// Số lần chết nhanh liên tiếp hiện tại.
    pub fn consecutive_quick(&self) -> u32 {
        self.consecutive_quick
    }

    /// Đặt lại đếm (bot đã sống lâu / đã cập nhật xong).
    pub fn reset(&mut self) {
        self.consecutive_quick = 0;
    }

    /// Tính thời gian chờ trước lần restart tiếp theo dựa trên thời
    /// gian sống `lived` của lần chạy vừa rồi. Trả `None` nếu bot
    /// sống đủ lâu (≥ 5s) — khi đó đếm lại từ đầu và restart ngay.
    pub fn next_delay(&mut self, lived: Duration) -> Option<Duration> {
        if lived >= QUICK_DEATH_THRESHOLD {
            self.consecutive_quick = 0;
            return None;
        }
        self.consecutive_quick = self.consecutive_quick.saturating_add(1);
        Some(backoff_delay(self.consecutive_quick))
    }
}

/// Mô tả ngắn cho log: "exit code 2", "killed by signal 15".
pub fn describe_status(status: &ExitStatus) -> String {
    if let Some(code) = status.code() {
        return format!("exit code {code}");
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = status.signal() {
            return format!("killed by signal {sig}");
        }
    }
    "terminated (no exit code)".to_string()
}

// ---------------------------------------------------------------------------
// Chạy lệnh ngoài (git / cargo) với timeout
// ---------------------------------------------------------------------------

#[derive(Debug)]
pub struct CmdOutput {
    pub stdout: String,
    pub stderr: String,
    pub status: ExitStatus,
}

/// Chạy 1 lệnh trong `cwd`, đợi tối đa `timeout_dur`; hết giờ thì kill
/// rồi trả Err. Output được ghi ra file tạm (không dùng pipe — tránh
/// deadlock khi lệnh in nhiều hơn pipe buffer, vd `cargo build`).
pub async fn run_command(
    program: &str,
    args: &[&str],
    cwd: &Path,
    timeout_dur: Duration,
) -> Result<CmdOutput, String> {
    let tag = format!("{}-{}-{}", std::process::id(), now_millis(), {
        static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        COUNTER.fetch_add(1, Ordering::SeqCst)
    });
    let out_path = std::env::temp_dir().join(format!("sup-out-{tag}.log"));
    let err_path = std::env::temp_dir().join(format!("sup-err-{tag}.log"));
    let out_file = std::fs::File::create(&out_path)
        .map_err(|e| format!("không tạo được file tạm output: {e}"))?;
    let err_file = std::fs::File::create(&err_path)
        .map_err(|e| format!("không tạo được file tạm output: {e}"))?;

    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdout(std::process::Stdio::from(out_file))
        .stderr(std::process::Stdio::from(err_file));
    // Không cho git hỏi mật khẩu tương tác — fail nhanh thay vì treo.
    if program == "git" || program.ends_with("/git") {
        cmd.env("GIT_TERMINAL_PROMPT", "0");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("không chạy được `{program}`: {e}"))?;

    let deadline = Instant::now() + timeout_dur;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    let _ = std::fs::remove_file(&out_path);
                    let _ = std::fs::remove_file(&err_path);
                    return Err(format!(
                        "hết thời gian chờ ({timeout_dur:?}) khi chạy `{program} {}`",
                        args.join(" ")
                    ));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&out_path);
                let _ = std::fs::remove_file(&err_path);
                return Err(format!("lỗi khi đợi `{program}`: {e}"));
            }
        }
    };
    let stdout = std::fs::read_to_string(&out_path).unwrap_or_default();
    let stderr = std::fs::read_to_string(&err_path).unwrap_or_default();
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&err_path);
    Ok(CmdOutput {
        stdout,
        stderr,
        status,
    })
}

// ---------------------------------------------------------------------------
// Git
// ---------------------------------------------------------------------------

pub async fn git_rev_parse_head(git_bin: &str, repo_dir: &Path) -> Result<String, String> {
    let out = run_command(
        git_bin,
        &["rev-parse", "HEAD"],
        repo_dir,
        Duration::from_secs(30),
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "git rev-parse HEAD thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(out.stdout.trim().to_string())
}

pub async fn git_pull(
    git_bin: &str,
    repo_dir: &Path,
    timeout_dur: Duration,
) -> Result<String, String> {
    let out = run_command(git_bin, &["pull"], repo_dir, timeout_dur).await?;
    if !out.status.success() {
        return Err(format!(
            "git pull thất bại ({}): {}",
            describe_status(&out.status),
            last_chars(&format!("{}{}", out.stdout, out.stderr), 500)
        ));
    }
    Ok(out.stdout)
}

/// Liệt kê file bẩn trong repo (`git status --porcelain`).
/// Trả về danh sách đường dẫn; repo sạch → vec rỗng.
/// Rename `cũ -> mới` thì lấy tên mới. Lệnh lỗi (vd không phải
/// git repo) → Err để nơi gọi quyết định (thường vẫn thử pull).
pub async fn git_dirty_files(git_bin: &str, repo_dir: &Path) -> Result<Vec<String>, String> {
    let out = run_command(
        git_bin,
        &["status", "--porcelain"],
        repo_dir,
        Duration::from_secs(30),
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "git status thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(out
        .stdout
        .lines()
        .filter_map(|l| {
            // Dạng `XY <path>` (XY = trạng thái staged/unstaged).
            let path = l.get(3..)?.trim();
            if path.is_empty() {
                return None;
            }
            let path = path.split(" -> ").last().unwrap_or(path).trim();
            let path = path.trim_matches('"');
            if path.is_empty() {
                None
            } else {
                Some(path.to_string())
            }
        })
        .collect())
}

/// Bỏ thay đổi local ở đúng 1 file (`git checkout -- <path>`).
/// Chỉ dùng cho file máy tự sửa (Cargo.lock) — KHÔNG gọi với
/// file user sửa tay.
pub async fn git_discard_file(git_bin: &str, repo_dir: &Path, path: &str) -> Result<(), String> {
    let out = run_command(
        git_bin,
        &["checkout", "--", path],
        repo_dir,
        Duration::from_secs(30),
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "git checkout -- {path} thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(())
}

pub async fn git_changed_files(
    git_bin: &str,
    repo_dir: &Path,
    old_sha: &str,
    new_sha: &str,
) -> Result<usize, String> {
    let out = run_command(
        git_bin,
        &["diff", "--name-only", old_sha, new_sha],
        repo_dir,
        Duration::from_secs(30),
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "git diff thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(out
        .stdout
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count())
}

// ---------------------------------------------------------------------------
// Cập nhật (exit 3)
// ---------------------------------------------------------------------------

pub struct UpdateOutcome {
    pub status: &'static str, // "success" | "failed"
    pub updated: bool,
    pub old_sha: String,
    pub new_sha: String,
    pub changed_files: usize,
    pub error: String,
    /// Ghi chú thêm để ghi vào file kết quả (vd đã tự bỏ Cargo.lock).
    pub note: String,
}

fn write_result_for(repo_dir: &Path, request: &Option<UpdateRequest>, outcome: &UpdateOutcome) {
    let Some(req) = request else { return };
    let result = UpdateResult {
        id: req.id.clone(),
        bot_name: req.bot_name.clone(),
        thread_id: req.thread_id.clone(),
        thread_type: req.thread_type,
        created_at: req.created_at,
        status: outcome.status.to_string(),
        updated: outcome.updated,
        old_sha: outcome.old_sha.clone(),
        new_sha: outcome.new_sha.clone(),
        changed_files: outcome.changed_files,
        error: outcome.error.chars().take(700).collect(),
        note: outcome.note.chars().take(300).collect(),
        completed_at: now_millis(),
    };
    match write_update_result(repo_dir, &result) {
        Ok(()) => log_line(&format!(
            "đã ghi data/update-result.json: status={} updated={} {}..{} ({} file)",
            result.status,
            result.updated,
            short_sha(&result.old_sha),
            short_sha(&result.new_sha),
            result.changed_files
        )),
        Err(e) => log_line(&format!("KHÔNG ghi được data/update-result.json: {e}")),
    }
}

/// Xử lý 1 lần thoát code 3: đọc request, git pull, đếm file đổi,
/// build lại nếu code đổi, rồi mới ghi result. Pull thất bại →
/// result failed, bot vẫn khởi động lại bằng code cũ để tự báo lỗi
/// về nhóm. Build thất bại → result failed (updated=false,
/// new_sha=old_sha) để nhóm không nhận tin "cập nhật thành công"
/// trong khi bot vẫn chạy binary cũ — chỉ ghi success khi build
/// đã xong (hoặc không cần build: không đổi code / binary ngoài
/// target/).
pub async fn do_update(cfg: &SupervisorConfig) -> UpdateOutcome {
    let request = read_update_request(&cfg.repo_dir);
    match &request {
        Some(req) => log_line(&format!(
            "cập nhật theo yêu cầu {} (nhóm {}, bot {})",
            req.id, req.thread_id, req.bot_name
        )),
        None => log_line(
            "cảnh báo: bot thoát code 3 nhưng không thấy data/update-request.json — vẫn git pull, không có file kết quả để báo",
        ),
    }
    let old_sha = git_rev_parse_head(&cfg.git_bin, &cfg.repo_dir)
        .await
        .unwrap_or_else(|e| {
            log_line(&format!("không đọc được commit hiện tại: {e}"));
            String::new()
        });
    // Cargo.lock hay bị cargo sửa lúc build trên máy (đổi version dep
    // phụ) nên `git pull` hay kẹt ở đúng file này dù user không sửa
    // gì tay — như lần pull 992d6bb7..6c6637d8 thất bại ngày 2026-11-28.
    // Chỉ file này bẩn → tự bỏ rồi pull tiếp. File khác bẩn → DỪNG
    // và báo rõ danh sách, KHÔNG bỏ thay đổi của user.
    let mut note = String::new();
    match git_dirty_files(&cfg.git_bin, &cfg.repo_dir).await {
        Ok(dirty) => {
            if !dirty.is_empty() {
                if dirty.len() == 1 && dirty[0] == "Cargo.lock" {
                    log_line(
                        "Cargo.lock bẩn (do cargo sửa lúc build) — tự bỏ thay đổi rồi pull tiếp",
                    );
                    if let Err(e) =
                        git_discard_file(&cfg.git_bin, &cfg.repo_dir, "Cargo.lock").await
                    {
                        let outcome = UpdateOutcome {
                            status: "failed",
                            updated: false,
                            old_sha: old_sha.clone(),
                            new_sha: old_sha.clone(),
                            changed_files: 0,
                            error: e,
                            note: String::new(),
                        };
                        write_result_for(&cfg.repo_dir, &request, &outcome);
                        return outcome;
                    }
                    note = "Đã tự bỏ thay đổi local ở Cargo.lock (do cargo sửa lúc build) rồi kéo code mới."
                        .to_string();
                } else {
                    let shown: Vec<&str> = dirty.iter().map(|s| s.as_str()).take(10).collect();
                    let mut list = shown.join(", ");
                    if dirty.len() > 10 {
                        list.push_str(&format!(" và {} file khác", dirty.len() - 10));
                    }
                    let e = format!(
                        "Không pull được: thư mục repo còn thay đổi chưa commit: {list}. Hãy commit hoặc bỏ thay đổi rồi chạy /update lại."
                    );
                    log_line(&e);
                    let outcome = UpdateOutcome {
                        status: "failed",
                        updated: false,
                        old_sha: old_sha.clone(),
                        new_sha: old_sha.clone(),
                        changed_files: 0,
                        error: e,
                        note: String::new(),
                    };
                    write_result_for(&cfg.repo_dir, &request, &outcome);
                    return outcome;
                }
            }
        }
        Err(e) => {
            // Không kiểm tra được trạng thái (vd không phải git repo) —
            // để git pull báo lỗi như cũ thay vì dừng sớm.
            log_line(&format!("không kiểm tra được file bẩn: {e} — vẫn thử git pull"));
        }
    }
    if let Err(e) = git_pull(&cfg.git_bin, &cfg.repo_dir, cfg.pull_timeout).await {
        log_line(&format!("git pull thất bại: {e}"));
        let outcome = UpdateOutcome {
            status: "failed",
            updated: false,
            old_sha: old_sha.clone(),
            new_sha: old_sha.clone(),
            changed_files: 0,
            error: e,
            note,
        };
        write_result_for(&cfg.repo_dir, &request, &outcome);
        return outcome;
    }
    log_line("git pull xong");
    let new_sha = git_rev_parse_head(&cfg.git_bin, &cfg.repo_dir)
        .await
        .unwrap_or_else(|_| old_sha.clone());
    let updated = !old_sha.is_empty() && new_sha != old_sha;
    let changed_files = if updated {
        git_changed_files(&cfg.git_bin, &cfg.repo_dir, &old_sha, &new_sha)
            .await
            .unwrap_or_else(|e| {
                log_line(&format!("không đếm được file đổi: {e}"));
                0
            })
    } else {
        0
    };
    // Code đổi + binary do cargo build trong repo → build TRƯỚC khi
    // ghi result success: build hỏng thì result phải là failed.
    if updated && bot_is_cargo_built(cfg) {
        log_line("code đã đổi — build lại bot (cargo build --release -p john-tran -p cache)...");
        if let Err(e) = rebuild_bot(cfg).await {
            log_line(&format!(
                "build thất bại: {e} — khởi động lại bằng binary cũ, bot sẽ báo lỗi về nhóm"
            ));
            let outcome = UpdateOutcome {
                status: "failed",
                updated: false,
                old_sha: old_sha.clone(),
                // Bot vẫn chạy commit cũ nên new_sha giữ old_sha
                // (format báo lỗi của bot hiển thị new_sha là
                // "phiên bản đang chạy").
                new_sha: old_sha,
                changed_files,
                error: e,
                note,
            };
            write_result_for(&cfg.repo_dir, &request, &outcome);
            return outcome;
        }
        log_line("build xong — khởi động lại bot bằng binary mới");
    } else if updated {
        log_line("bot chạy bằng binary ngoài target/ — bỏ qua bước build, khởi động lại bằng binary cũ (cần build tay nếu muốn dùng code mới)");
    }
    let outcome = UpdateOutcome {
        status: "success",
        updated,
        old_sha,
        new_sha,
        changed_files,
        error: String::new(),
        note,
    };
    write_result_for(&cfg.repo_dir, &request, &outcome);
    outcome
}

/// Build lại bot sau khi pull có thay đổi. Chỉ có ý nghĩa khi bot chạy
/// bằng binary do cargo build ra trong thư mục target (`../johntran-target`
/// cạnh repo theo `.cargo/config.toml`, hoặc `target/` cũ trong repo) —
/// nếu BOT_BIN trỏ ra ngoài thì build không đổi được binary đang chạy
/// nên bỏ qua.
pub fn bot_is_cargo_built(cfg: &SupervisorConfig) -> bool {
    let bin = normalize_lexical(&cfg.bot_bin);
    bin.starts_with(cargo_target_dir(&cfg.repo_dir))
        || bin.starts_with(normalize_lexical(&cfg.repo_dir.join("target")))
}

pub async fn rebuild_bot(cfg: &SupervisorConfig) -> Result<String, String> {
    let out = run_command(
        &cfg.cargo_bin,
        &["build", "--release", "-p", "john-tran", "-p", "cache"],
        &cfg.repo_dir,
        cfg.build_timeout,
    )
    .await?;
    if !out.status.success() {
        return Err(format!(
            "cargo build thất bại ({}): {}",
            describe_status(&out.status),
            last_chars(&format!("{}{}", out.stdout, out.stderr), 800)
        ));
    }
    Ok(out.stdout)
}

// ---------------------------------------------------------------------------
// Cấu hình
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct SupervisorConfig {
    pub repo_dir: PathBuf,
    pub bot_bin: PathBuf,
    pub bot_args: Vec<String>,
    pub git_bin: String,
    pub cargo_bin: String,
    pub pull_timeout: Duration,
    pub build_timeout: Duration,
}

fn env_secs(name: &str, default: u64) -> Duration {
    // Tên cũ `JT_<name>` vẫn được chấp nhận (fallback) để máy cũ
    // đã export `JT_*` không vỡ.
    std::env::var(name)
        .or_else(|_| std::env::var(format!("JT_{name}")))
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(default))
}

impl SupervisorConfig {
    /// Repo dir: tham số dòng lệnh đầu tiên, rồi `REPO_DIR`, rồi
    /// thư mục làm việc hiện tại. Luôn đổi thành đường dẫn tuyệt đối để
    /// binary con (cwd = repo) và đường dẫn target/ không lệch nhau.
    pub fn from_env() -> Self {
        let mut repo_dir = std::env::args()
            .nth(1)
            .map(PathBuf::from)
            .or_else(|| std::env::var("REPO_DIR").or_else(|_| std::env::var("JT_REPO_DIR")).ok().map(PathBuf::from))
            .unwrap_or_else(|| {
                std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
            });
        if repo_dir.is_relative() {
            if let Ok(cwd) = std::env::current_dir() {
                repo_dir = cwd.join(repo_dir);
            }
        }
        let bot_bin = std::env::var("BOT_BIN").or_else(|_| std::env::var("JT_BOT_BIN")).ok().map(|p| {
            let pb = PathBuf::from(p);
            // Tuyệt đối, hoặc tên trần (1 component, vd "john-tran") thì
            // giữ nguyên để PATH resolve; đường dẫn tương đối có `/`
            // (vd "../johntran-target/release/john-tran") thì tính từ repo dir.
            if pb.is_absolute() || pb.components().count() <= 1 {
                pb
            } else {
                repo_dir.join(pb)
            }
        });
        let bot_bin = bot_bin.unwrap_or_else(|| resolve_bot_bin(&repo_dir));
        let bot_args = std::env::var("BOT_ARGS").or_else(|_| std::env::var("JT_BOT_ARGS"))
            .ok()
            .map(|s| s.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default();
        SupervisorConfig {
            repo_dir,
            bot_bin,
            bot_args,
            git_bin: std::env::var("GIT_BIN").or_else(|_| std::env::var("JT_GIT_BIN")).unwrap_or_else(|_| "git".to_string()),
            cargo_bin: std::env::var("CARGO_BIN").or_else(|_| std::env::var("JT_CARGO_BIN")).unwrap_or_else(|_| "cargo".to_string()),
            pull_timeout: env_secs("SUPERVISOR_PULL_TIMEOUT_SECS", 120),
            build_timeout: env_secs("SUPERVISOR_BUILD_TIMEOUT_SECS", 600),
        }
    }
}

/// Chuẩn hoá đường dẫn theo từ: bỏ `.`, rút gọn `..` với thành phần
/// trước đó (không chạm filesystem nên dùng được cả khi thư mục chưa
/// tồn tại). Dùng để so sánh `BOT_BIN` với thư mục target dù một bên
/// viết `../johntran-target` còn bên kia viết đường dẫn tuyệt đối.
fn normalize_lexical(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Thư mục build của cargo: `../johntran-target` cạnh repo (khớp
/// `.cargo/config.toml` ở gốc repo — repo không còn phình vì `target/`).
/// Trả đường dẫn đã chuẩn hoá (không còn `..`) để so sánh ổn định.
pub fn cargo_target_dir(repo_dir: &Path) -> PathBuf {
    normalize_lexical(&repo_dir.join("../johntran-target"))
}

/// Tìm binary bot: `../johntran-target/release` trước (theo
/// `.cargo/config.toml`), rồi `../johntran-target/debug`, rồi
/// `target/release` / `target/debug` cũ trong repo (tương thích máy cũ),
/// cuối cùng là `john-tran` trên PATH (khi đó bước build sau pull sẽ bị bỏ qua).
pub fn resolve_bot_bin(repo_dir: &Path) -> PathBuf {
    let target = cargo_target_dir(repo_dir);
    for cand in [
        target.join("release/john-tran"),
        target.join("debug/john-tran"),
        repo_dir.join("target/release/john-tran"),
        repo_dir.join("target/debug/john-tran"),
    ] {
        if cand.exists() {
            return cand;
        }
    }
    PathBuf::from("john-tran")
}

// ---------------------------------------------------------------------------
// Vòng giám sát
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Iteration {
    Continue,
    Exit(i32),
}

/// Chạy 1 lượt bot rồi xử lý mã thoát của nó. `shutdown` được task tín
/// hiệu trong `run()` đặt thành true khi nhận Ctrl-C/SIGTERM — khi đó
/// supervisor kill bot và thoát 130 thay vì khởi động lại. `backoff`
/// giữ đếm số lần bot chết nhanh liên tiếp qua các lượt (để restart
/// có chờ tăng dần thay vì lặp ngay).
pub async fn run_iteration(
    cfg: &SupervisorConfig,
    shutdown: &AtomicBool,
    backoff: &mut RestartBackoff,
) -> Iteration {
    let mut cmd = Command::new(&cfg.bot_bin);
    cmd.args(&cfg.bot_args)
        .current_dir(&cfg.repo_dir)
        // Để /update của bot được phép chạy (router kiểm tra biến này).
        .env("UPDATE_SUPERVISOR", "1");
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            log_line(&format!(
                "KHÔNG khởi động được bot {:?}: {e} (thử `cargo build --release` trong repo rồi chạy lại)",
                cfg.bot_bin
            ));
            return Iteration::Exit(1);
        }
    };
    let pid = child.id().unwrap_or(0);
    log_line(&format!(
        "khởi động bot (pid {pid}): {:?} {}",
        cfg.bot_bin,
        cfg.bot_args.join(" ")
    ));
    let started = Instant::now();
    // Đợi bot thoát, kiểm tra cờ shutdown mỗi 200ms (try_wait không
    // block nên không kẹt khi nhận tín hiệu).
    let status = loop {
        if shutdown.load(Ordering::SeqCst) {
            log_line("nhận tín hiệu dừng — kill bot rồi thoát");
            let _ = child.kill().await;
            let _ = child.wait().await;
            return Iteration::Exit(130);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => tokio::time::sleep(Duration::from_millis(200)).await,
            Err(e) => {
                log_line(&format!("lỗi khi đợi bot thoát: {e}"));
                return Iteration::Exit(1);
            }
        }
    };
    let lived = started.elapsed();
    log_line(&format!(
        "bot thoát: {} (đã chạy {:.1}s)",
        describe_status(&status),
        lived.as_secs_f64()
    ));
    match decide_after_exit(&status) {
        ExitAction::Restart => {
            // Bot chết nhanh liên tiếp → chờ tăng dần trước khi
            // restart (5s → 60s); bot sống ≥ 5s thì restart ngay
            // và đếm lại từ đầu.
            if let Some(delay) = backoff.next_delay(lived) {
                log_line(&format!(
                    "cảnh báo: bot thoát rất nhanh sau khi khởi động ({:.1}s, lần {} liên tiếp) — chờ {:?} trước khi khởi động lại, kiểm tra config/account nếu lặp lại",
                    lived.as_secs_f64(),
                    backoff.consecutive_quick(),
                    delay
                ));
                tokio::time::sleep(delay).await;
            }
            Iteration::Continue
        }
        ExitAction::Update => {
            // Build đã chạy trong do_update (chỉ ghi success khi
            // build xong); ở đây chỉ log rồi khởi động lại.
            backoff.reset();
            let outcome = do_update(cfg).await;
            if outcome.status == "success" && outcome.updated {
                log_line("khởi động lại bot bằng binary mới");
            } else if outcome.status == "success" {
                log_line("đã ở bản mới nhất — khởi động lại bot");
            } else {
                log_line(&format!(
                    "cập nhật thất bại: {} — khởi động lại bằng binary cũ, bot sẽ báo lỗi về nhóm",
                    outcome.error
                ));
            }
            Iteration::Continue
        }
        ExitAction::Exit(code) => {
            backoff.reset();
            log_line(&format!("supervisor thoát theo bot (code {code})"));
            Iteration::Exit(code)
        }
    }
}

/// Đợi Ctrl-C hoặc SIGTERM rồi báo về qua cờ (task nền trong `run`).
async fn wait_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        match signal(SignalKind::terminate()) {
            Ok(mut term) => {
                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {},
                    _ = term.recv() => {},
                }
            }
            Err(_) => {
                let _ = tokio::signal::ctrl_c().await;
            }
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

/// Vòng giám sát chính: lặp `run_iteration` đến khi bot thoát bằng mã
/// không phải 2/3 thì trả mã đó làm mã thoát của supervisor.
pub async fn run(cfg: &SupervisorConfig) -> i32 {
    let shutdown = Arc::new(AtomicBool::new(false));
    {
        let shutdown = Arc::clone(&shutdown);
        tokio::spawn(async move {
            wait_shutdown_signal().await;
            shutdown.store(true, Ordering::SeqCst);
        });
    }
    log_line(&format!(
        "john-tran-supervisor khởi động — repo {:?}, bot {:?}, pull timeout {:?}, build timeout {:?}",
        cfg.repo_dir, cfg.bot_bin, cfg.pull_timeout, cfg.build_timeout
    ));
    let mut backoff = RestartBackoff::new();
    loop {
        match run_iteration(cfg, &shutdown, &mut backoff).await {
            Iteration::Continue => {}
            Iteration::Exit(code) => return code,
        }
    }
}

// ---------------------------------------------------------------------------
// Tests — dùng tiến trình con giả (sh / script git, cargo giả),
// không cần bot thật, không cần đăng nhập Zalo.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU64;

    fn test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "sup-test-{}-{}-{}",
            std::process::id(),
            n,
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_request(repo: &Path, id: &str) {
        std::fs::create_dir_all(repo.join("data")).unwrap();
        let req = serde_json::json!({
            "id": id,
            "botName": "JohnTran Bot",
            "threadId": "123",
            "threadType": 1,
            "createdAt": 1700000000000u64,
        });
        std::fs::write(
            request_path(repo),
            serde_json::to_string_pretty(&req).unwrap(),
        )
        .unwrap();
    }

    /// Script git giả: `rev-parse HEAD` trả OLD ở lần gọi đầu, NEW ở
    /// các lần sau; `pull` fail nếu có file pull_fail; `diff` in nội
    /// dung file diff; `status` in nội dung file status (porcelain,
    /// test tự ghi); `checkout` ghi lại lời gọi; `pull` ghi dấu
    /// pull_calls để test biết pull có chạy không. Trả về đường dẫn
    /// script (đã chmod +x).
    fn write_fake_git(dir: &Path, old: &str, new: &str, diff: &str, pull_fail: bool) -> PathBuf {
        let state = dir.join("git-state");
        std::fs::create_dir_all(&state).unwrap();
        std::fs::write(state.join("diff"), diff).unwrap();
        if pull_fail {
            std::fs::write(state.join("pull_fail"), "").unwrap();
        }
        let script = format!(
            r#"#!/bin/sh
STATE_DIR="{state}"
if [ "$1" = "rev-parse" ]; then
  n=0
  if [ -f "$STATE_DIR/n" ]; then n=$(cat "$STATE_DIR/n"); fi
  n=$((n + 1))
  echo "$n" > "$STATE_DIR/n"
  if [ "$n" = "1" ]; then echo "{old}"; else echo "{new}"; fi
  exit 0
fi
if [ "$1" = "pull" ]; then
  echo "pull" >> "$STATE_DIR/pull_calls"
  if [ -f "$STATE_DIR/pull_fail" ]; then echo "fatal: unable to connect" >&2; exit 1; fi
  echo "Already up to date."
  exit 0
fi
if [ "$1" = "status" ]; then
  cat "$STATE_DIR/status" 2>/dev/null
  exit 0
fi
if [ "$1" = "checkout" ]; then
  echo "$@" >> "$STATE_DIR/checkout_calls"
  exit 0
fi
if [ "$1" = "diff" ]; then
  cat "$STATE_DIR/diff"
  exit 0
fi
echo "unknown git args: $@" >&2
exit 1
"#,
            state = state.display()
        );
        let path = dir.join("fake-git");
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// Script cargo giả: ghi lại tham số rồi báo build thành công.
    fn write_fake_cargo(dir: &Path) -> PathBuf {
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/cargo_calls"
echo "   Compiling john-tran v1.2.0"
echo "    Finished release profile"
exit 0
"#,
            dir = dir.display()
        );
        let path = dir.join("fake-cargo");
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    /// Script cargo giả luôn build thất bại (exit 1, in lỗi ra stderr).
    fn write_fake_cargo_failing(dir: &Path) -> PathBuf {
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/cargo_calls"
echo "error: could not compile john-tran" >&2
exit 1
"#,
            dir = dir.display()
        );
        let path = dir.join("fake-cargo-fail");
        std::fs::write(&path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    fn test_cfg(repo: &Path, bot: &str, bot_args: &[&str], git: &str, cargo: &str) -> SupervisorConfig {
        SupervisorConfig {
            repo_dir: repo.to_path_buf(),
            bot_bin: PathBuf::from(bot),
            bot_args: bot_args.iter().map(|s| s.to_string()).collect(),
            git_bin: git.to_string(),
            cargo_bin: cargo.to_string(),
            pull_timeout: Duration::from_secs(10),
            build_timeout: Duration::from_secs(10),
        }
    }

    fn never_shutdown() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn timestamp_epoch_0_la_1970_gio_vn() {
        assert_eq!(format_timestamp(0), "1970-01-01 07:00:00 +07");
    }

    #[test]
    fn timestamp_known_value() {
        // 1700000000 = 2023-11-14 22:13:20 UTC → +07 = 2023-11-15 05:13:20.
        assert_eq!(format_timestamp(1_700_000_000_000), "2023-11-15 05:13:20 +07");
    }

    #[test]
    fn short_sha_cases() {
        assert_eq!(short_sha("abcdef1234567890"), "abcdef1");
        assert_eq!(short_sha(""), "unknown");
        assert_eq!(short_sha("xyz"), "unknown");
    }

    #[test]
    fn decide_exit_codes() {
        for (code, want) in [
            (0, ExitAction::Exit(0)),
            (1, ExitAction::Exit(1)),
            (2, ExitAction::Restart),
            (3, ExitAction::Update),
            (42, ExitAction::Exit(42)),
            // Panic / chết vì signal → restart (có backoff).
            (101, ExitAction::Restart),
            (134, ExitAction::Restart),
            (137, ExitAction::Restart),
            (139, ExitAction::Restart),
        ] {
            let status = std::process::Command::new("sh")
                .arg("-c")
                .arg(format!("exit {code}"))
                .status()
                .unwrap();
            assert_eq!(decide_after_exit(&status), want, "code {code}");
            assert!(describe_status(&status).contains(&format!("exit code {code}")));
        }
        // Bị kill bởi signal → không có exit code → Restart (có
        // backoff), supervisor không thoát theo.
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg("kill -TERM $$")
            .status()
            .unwrap();
        assert!(status.code().is_none());
        assert_eq!(decide_after_exit(&status), ExitAction::Restart);
        assert!(describe_status(&status).contains("signal 15"));
    }

    #[test]
    fn backoff_delay_tang_dan_va_gioi_han_60s() {
        assert_eq!(backoff_delay(0), Duration::ZERO);
        assert_eq!(backoff_delay(1), Duration::from_secs(5));
        assert_eq!(backoff_delay(2), Duration::from_secs(10));
        assert_eq!(backoff_delay(3), Duration::from_secs(20));
        assert_eq!(backoff_delay(4), Duration::from_secs(40));
        assert_eq!(backoff_delay(5), Duration::from_secs(60));
        assert_eq!(backoff_delay(10), Duration::from_secs(60));
    }

    #[test]
    fn restart_backoff_dem_lai_khi_bot_song_lau() {
        let mut b = RestartBackoff::new();
        assert_eq!(
            b.next_delay(Duration::from_millis(100)),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            b.next_delay(Duration::from_millis(100)),
            Some(Duration::from_secs(10))
        );
        assert_eq!(b.consecutive_quick(), 2);
        // Bot sống ≥ 5s → restart ngay, đếm lại từ đầu.
        assert_eq!(b.next_delay(Duration::from_secs(6)), None);
        assert_eq!(b.consecutive_quick(), 0);
        assert_eq!(
            b.next_delay(Duration::from_millis(100)),
            Some(Duration::from_secs(5))
        );
    }

    #[test]
    fn request_result_roundtrip() {
        let dir = test_dir("roundtrip");
        // Chưa có file → None.
        assert!(read_update_request(&dir).is_none());
        write_request(&dir, "req-1");
        let req = read_update_request(&dir).unwrap();
        assert_eq!(req.id, "req-1");
        assert_eq!(req.bot_name, "JohnTran Bot");
        assert_eq!(req.thread_id, "123");
        assert_eq!(req.thread_type, 1);

        let result = UpdateResult {
            id: "req-1".to_string(),
            bot_name: "JohnTran Bot".to_string(),
            thread_id: "123".to_string(),
            thread_type: 1,
            created_at: 1700000000000,
            status: "success".to_string(),
            updated: true,
            old_sha: "a".repeat(40),
            new_sha: "b".repeat(40),
            changed_files: 3,
            error: String::new(),
            note: "ghi chú thử".to_string(),
            completed_at: 1700000001000,
        };
        write_update_result(&dir, &result).unwrap();
        // Result đã ghi, request cùng id đã bị xóa.
        assert!(request_path(&dir).exists() == false);
        let back: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(back, result);
        assert_eq!(back.status, "success");
        assert!(back.updated);
        assert_eq!(back.note, "ghi chú thử");

        // Result id khác → request còn nguyên.
        write_request(&dir, "req-2");
        let mut other = result.clone();
        other.id = "req-9".to_string();
        write_update_result(&dir, &other).unwrap();
        assert!(request_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_command_ok_va_timeout() {
        let dir = test_dir("run-cmd");
        let out = run_command("sh", &["-c", "echo hello"], &dir, Duration::from_secs(5))
            .await
            .unwrap();
        assert!(out.status.success());
        assert_eq!(out.stdout.trim(), "hello");

        let err = run_command("sh", &["-c", "sleep 5"], &dir, Duration::from_millis(200)).await;
        assert!(err.is_err());
        assert!(err.unwrap_err().contains("hết thời gian chờ"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_update_khong_co_thay_doi() {
        let dir = test_dir("no-change");
        write_request(&dir, "req-1");
        let sha = "1111111111111111111111111111111111111111";
        let git = write_fake_git(&dir, sha, sha, "", false);
        let cfg = test_cfg(
            &dir,
            "sh",
            &[],
            git.to_str().unwrap(),
            "cargo",
        );
        let out = do_update(&cfg).await;
        assert_eq!(out.status, "success");
        assert!(!out.updated);
        assert_eq!(out.changed_files, 0);
        assert_eq!(out.old_sha, sha);
        assert_eq!(out.new_sha, sha);
        // Result đã ghi, request đã xóa.
        assert!(request_path(&dir).exists() == false);
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "success");
        assert!(!res.updated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_update_co_thay_doi_dem_dung_file() {
        let dir = test_dir("changed");
        write_request(&dir, "req-2");
        let old = "1111111111111111111111111111111111111111";
        let new = "2222222222222222222222222222222222222222";
        let git = write_fake_git(&dir, old, new, "src/main.rs\ncrates/x.rs\n", false);
        let cfg = test_cfg(
            &dir,
            "sh",
            &[],
            git.to_str().unwrap(),
            "cargo",
        );
        let out = do_update(&cfg).await;
        assert_eq!(out.status, "success");
        assert!(out.updated);
        assert_eq!(out.changed_files, 2);
        assert_eq!(out.old_sha, old);
        assert_eq!(out.new_sha, new);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_update_pull_fail_ghi_failed() {
        let dir = test_dir("pull-fail");
        write_request(&dir, "req-3");
        let sha = "1111111111111111111111111111111111111111";
        let git = write_fake_git(&dir, sha, sha, "", true);
        let cfg = test_cfg(
            &dir,
            "sh",
            &[],
            git.to_str().unwrap(),
            "cargo",
        );
        let out = do_update(&cfg).await;
        assert_eq!(out.status, "failed");
        assert!(!out.updated);
        assert!(out.error.contains("git pull thất bại"));
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "failed");
        assert!(!res.error.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_update_chi_ban_cargo_lock_thi_tu_bo_roi_pull() {
        // Lỗi thật ngày 2026-11-28: pull 992d6bb7..6c6637d8 kẹt vì
        // Cargo.lock bẩn (do cargo sửa lúc build). Chỉ file này bẩn
        // → supervisor tự bỏ rồi pull tiếp, ghi chú vào kết quả.
        let dir = test_dir("dirty-lock");
        write_request(&dir, "req-5");
        let old = "1111111111111111111111111111111111111111";
        let new = "2222222222222222222222222222222222222222";
        let git = write_fake_git(&dir, old, new, "Cargo.lock\n", false);
        std::fs::write(dir.join("git-state/status"), " M Cargo.lock\n").unwrap();
        let cfg = test_cfg(&dir, "sh", &[], git.to_str().unwrap(), "cargo");
        let out = do_update(&cfg).await;
        assert_eq!(out.status, "success");
        assert!(out.updated);
        assert!(out.note.contains("Cargo.lock"));
        // Đã gọi `git checkout -- Cargo.lock` rồi mới pull.
        let calls = std::fs::read_to_string(dir.join("git-state/checkout_calls")).unwrap();
        assert!(
            calls.contains("checkout -- Cargo.lock"),
            "checkout không được gọi: {calls}"
        );
        assert!(dir.join("git-state/pull_calls").exists());
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "success");
        assert!(res.note.contains("Cargo.lock"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_update_ban_file_khac_thi_dung_bao_danh_sach() {
        // File user sửa tay thì KHÔNG được tự bỏ — dừng và báo rõ.
        let dir = test_dir("dirty-other");
        write_request(&dir, "req-6");
        let sha = "1111111111111111111111111111111111111111";
        let git = write_fake_git(&dir, sha, sha, "", false);
        std::fs::write(dir.join("git-state/status"), " M config.toml\n M Cargo.lock\n").unwrap();
        let cfg = test_cfg(&dir, "sh", &[], git.to_str().unwrap(), "cargo");
        let out = do_update(&cfg).await;
        assert_eq!(out.status, "failed");
        assert!(!out.updated);
        assert!(
            out.error.contains("config.toml"),
            "lỗi phải nêu file bẩn: {}",
            out.error
        );
        assert!(out.error.contains("Cargo.lock"));
        // Không pull, không checkout.
        assert!(!dir.join("git-state/pull_calls").exists());
        assert!(!dir.join("git-state/checkout_calls").exists());
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "failed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn git_dirty_files_parse_rename_va_untracked() {
        let dir = test_dir("dirty-parse");
        let git = write_fake_git(&dir, "a", "a", "", false);
        std::fs::write(
            dir.join("git-state/status"),
            " M Cargo.lock\n?? moi.txt\nR  cu.rs -> moi.rs\n",
        )
        .unwrap();
        let dirty = git_dirty_files(git.to_str().unwrap(), &dir).await.unwrap();
        assert_eq!(dirty, vec!["Cargo.lock", "moi.txt", "moi.rs"]);
        // Trạng thái sạch → vec rỗng.
        std::fs::write(dir.join("git-state/status"), "").unwrap();
        let dirty = git_dirty_files(git.to_str().unwrap(), &dir).await.unwrap();
        assert!(dirty.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn bot_is_cargo_built_nhan_target_ngoai_repo() {
        // Setup thật của user: target-dir = ../johntran-target
        // (theo .cargo/config.toml) → binary ở đó PHẢI được coi là
        // cargo-built để supervisor build lại khi /update.
        let dir = test_dir("target-ngoai");
        let bin = cargo_target_dir(&dir).join("release/john-tran");
        let cfg = test_cfg(&dir, bin.to_str().unwrap(), &[], "git", "cargo");
        assert!(bot_is_cargo_built(&cfg));
        // Binary ngoài hẳn (vd /usr/local/bin) → không build.
        let cfg = test_cfg(&dir, "/usr/local/bin/john-tran", &[], "git", "cargo");
        assert!(!bot_is_cargo_built(&cfg));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn do_update_build_fail_ghi_failed_khong_bao_success() {
        // Lỗi 1: pull có code mới nhưng cargo build hỏng → result
        // phải là failed (updated=false), không được success.
        let dir = test_dir("build-fail");
        write_request(&dir, "req-4");
        let old = "1111111111111111111111111111111111111111";
        let new = "2222222222222222222222222222222222222222";
        let git = write_fake_git(&dir, old, new, "src/main.rs\n", false);
        let cargo = write_fake_cargo_failing(&dir);
        let bin_dir = dir.join("target/release");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let cfg = test_cfg(
            &dir,
            bin_dir.join("john-tran").to_str().unwrap(),
            &[],
            git.to_str().unwrap(),
            cargo.to_str().unwrap(),
        );
        assert!(bot_is_cargo_built(&cfg));
        let out = do_update(&cfg).await;
        assert_eq!(out.status, "failed");
        assert!(!out.updated);
        assert_eq!(out.new_sha, old, "bot vẫn chạy commit cũ");
        assert!(out.error.contains("cargo build thất bại"));
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "failed");
        assert!(!res.updated);
        assert!(!res.error.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_iteration_exit_2_restart_exit_0_1_thoat_theo() {
        let dir = test_dir("iter-codes");
        let shutdown = never_shutdown();
        let cfg = test_cfg(&dir, "sh", &["-c", "exit 2"], "git", "cargo");
        assert_eq!(run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await, Iteration::Continue);

        let cfg = test_cfg(&dir, "sh", &["-c", "exit 0"], "git", "cargo");
        assert_eq!(run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await, Iteration::Exit(0));

        let cfg = test_cfg(&dir, "sh", &["-c", "exit 1"], "git", "cargo");
        assert_eq!(run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await, Iteration::Exit(1));

        // Không khởi động được bot → Exit(1).
        let cfg = test_cfg(&dir, "/khong/co/binary/nay", &[], "git", "cargo");
        assert_eq!(run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await, Iteration::Exit(1));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_iteration_exit_101_panic_thi_restart() {
        // Lỗi 3: bot panic (101) → supervisor khởi động lại thay vì
        // thoát theo. Bot chết nhanh nên có backoff 5s (test này
        // mất ~5s).
        let dir = test_dir("iter-panic");
        let shutdown = never_shutdown();
        let cfg = test_cfg(&dir, "sh", &["-c", "exit 101"], "git", "cargo");
        assert_eq!(
            run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await,
            Iteration::Continue
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_iteration_exit_3_pull_roi_restart() {
        let dir = test_dir("iter-update");
        write_request(&dir, "req-9");
        let sha = "1111111111111111111111111111111111111111";
        let git = write_fake_git(&dir, sha, sha, "", false);
        let shutdown = never_shutdown();
        let cfg = test_cfg(
            &dir,
            "sh",
            &["-c", "exit 3"],
            git.to_str().unwrap(),
            "cargo",
        );
        assert_eq!(run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await, Iteration::Continue);
        // Result success, updated=false (không đổi SHA) → không build.
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "success");
        assert!(!res.updated);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_iteration_exit_3_co_doi_thi_build_lai() {
        let dir = test_dir("iter-rebuild");
        write_request(&dir, "req-10");
        let old = "1111111111111111111111111111111111111111";
        let new = "2222222222222222222222222222222222222222";
        let git = write_fake_git(&dir, old, new, "src/main.rs\n", false);
        let cargo = write_fake_cargo(&dir);
        // Bot giả nằm trong target/release/ và thoát 3 → supervisor
        // phải gọi cargo build rồi mới khởi động lại.
        let bin_dir = dir.join("target/release");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let bot_bin = bin_dir.join("john-tran");
        std::fs::write(&bot_bin, "#!/bin/sh\nexit 3\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&bot_bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let shutdown = never_shutdown();
        let cfg = test_cfg(
            &dir,
            bot_bin.to_str().unwrap(),
            &[],
            git.to_str().unwrap(),
            cargo.to_str().unwrap(),
        );
        assert!(bot_is_cargo_built(&cfg));
        assert_eq!(run_iteration(&cfg, &shutdown, &mut RestartBackoff::new()).await, Iteration::Continue);
        let calls = std::fs::read_to_string(dir.join("cargo_calls")).unwrap();
        assert!(
            calls.contains("build --release -p john-tran -p cache"),
            "cargo không được gọi đúng: {calls}"
        );
        let res: UpdateResult =
            serde_json::from_str(&std::fs::read_to_string(result_path(&dir)).unwrap()).unwrap();
        assert_eq!(res.status, "success");
        assert!(res.updated);
        assert_eq!(res.changed_files, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn resolve_bot_bin_uu_tien_release() {
        let dir = test_dir("resolve-bin");
        assert_eq!(resolve_bot_bin(&dir), PathBuf::from("john-tran"));
        let rel = dir.join("target/release");
        std::fs::create_dir_all(&rel).unwrap();
        std::fs::write(rel.join("john-tran"), "").unwrap();
        assert_eq!(resolve_bot_bin(&dir), rel.join("john-tran"));
        let dbg = dir.join("target/debug");
        std::fs::create_dir_all(&dbg).unwrap();
        std::fs::write(dbg.join("john-tran"), "").unwrap();
        // Release vẫn được ưu tiên khi cả 2 đều có.
        assert_eq!(resolve_bot_bin(&dir), rel.join("john-tran"));
        // Thư mục target mới ngoài repo được ưu tiên hơn target/ cũ.
        let new_rel = cargo_target_dir(&dir).join("release");
        std::fs::create_dir_all(&new_rel).unwrap();
        std::fs::write(new_rel.join("john-tran"), "").unwrap();
        assert_eq!(resolve_bot_bin(&dir), new_rel.join("john-tran"));
        let new_dbg = cargo_target_dir(&dir).join("debug");
        std::fs::create_dir_all(&new_dbg).unwrap();
        std::fs::write(new_dbg.join("john-tran"), "").unwrap();
        // Release mới vẫn được ưu tiên khi cả release + debug mới đều có.
        assert_eq!(resolve_bot_bin(&dir), new_rel.join("john-tran"));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(cargo_target_dir(&dir));
    }

    #[test]
    fn bot_is_cargo_built_nhan_ra_target_ngoai_repo() {
        let dir = test_dir("cargo-built-new");
        // Binary trong ../johntran-target (mới) → cargo build ra.
        let new_bin = cargo_target_dir(&dir).join("release/john-tran");
        let cfg = test_cfg(&dir, new_bin.to_str().unwrap(), &[], "git", "cargo");
        assert!(bot_is_cargo_built(&cfg));
        // Binary trong target/ cũ trong repo → vẫn tính là cargo build ra.
        let old_bin = dir.join("target/release/john-tran");
        let cfg = test_cfg(&dir, old_bin.to_str().unwrap(), &[], "git", "cargo");
        assert!(bot_is_cargo_built(&cfg));
        // Binary ngoài hẳn (BOT_BIN trỏ ra ngoài) → không build lại.
        let cfg = test_cfg(&dir, "/opt/bot/john-tran", &[], "git", "cargo");
        assert!(!bot_is_cargo_built(&cfg));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
