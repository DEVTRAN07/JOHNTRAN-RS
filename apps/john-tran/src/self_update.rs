//! Updater tách riêng cho `/update` khi bot chạy trực tiếp (không có
//! tiến trình giám sát).
//!
//! Luồng đầy đủ (đường trực tiếp):
//! 1. User gõ `/update` trong nhóm → router ghi `data/update-request.json`
//!    (như đường supervisor), spawn tiến trình này — chính binary bot
//!    chạy với cờ `--jt-self-update <repo_dir> [-- <argv gốc>]` — rồi
//!    bot hẹn thoát code 0 sau 1.5s để ack kịp gửi.
//! 2. Updater (process group mới, sống sau khi bot thoát) làm đúng việc
//!    mà supervisor làm khi nhận exit 3: git pull (+ `cargo build
//!    --release` nếu code đổi), ghi kết quả vào `data/update-result.json`
//!    đúng shape JS `completeUpdate`, rồi exec lại binary bot mới.
//! 3. Bot mới khởi động, `main.rs` đọc `data/update-result.json` và báo
//!    kết quả về đúng nhóm đã gọi `/update` (đường báo cáo chung với
//!    supervisor — xem `update_report.rs`).
//!
//! Hành vi khớp supervisor (`apps/john-tran-supervisor/src/lib.rs`,
//! `do_update`) ở những điểm sau để 2 đường không lệch nhau:
//! - Chỉ `Cargo.lock` bẩn (do cargo sửa lúc build) thì tự bỏ rồi pull
//!   tiếp; file khác bẩn thì DỪNG và báo lỗi, không pull.
//! - Build thất bại → result `failed`, `new_sha` giữ `old_sha` (bot vẫn
//!   chạy commit cũ), rồi vẫn exec lại binary cũ để bot lên và báo lỗi.
//! - Binary không nằm trong thư mục target của cargo thì BỎ QUA bước
//!   build (build cũng không đổi được binary đang chạy) nhưng vẫn pull
//!   và báo success như supervisor.
//! - Pull/build có timeout (mặc định 120s / 600s, chỉnh bằng
//!   `SUPERVISOR_PULL_TIMEOUT_SECS` / `SUPERVISOR_BUILD_TIMEOUT_SECS`,
//!   fallback `JT_*` — cùng tên env supervisor dùng).
//!
//! An toàn:
//! - Mọi bước lỗi đều cố exec lại binary cũ (bot lên lại) thay vì để
//!   bot nằm im; chỉ khi không exec được mới `exit(1)`.
//! - Trước khi exec lại bot mới, updater chờ pid bot cũ thoát hẳn
//!   (tối đa 30s) — đường lỗi nhanh mà exec ngay sẽ chạy 2 bot cùng lúc.
//! - `git` không được hỏi mật khẩu tương tác (`GIT_TERMINAL_PROMPT=0`)
//!   để updater không treo.
//! - Kết quả + log ghi vào `data/` (gitignored: `data/*`), không commit.
//! - Updater KHÔNG login Zalo, không gửi tin — kênh báo cáo duy nhất là
//!   file `data/update-result.json` mà bot mới đọc.
//!
//! Chế độ này chạy trong chính binary `john-tran` (không thêm binary
//! mới vào workspace) để updater luôn có sẵn đúng chỗ binary bot đang
//! chạy — kể cả khi user build bằng `-p john-tran` hay target-dir riêng.

use crate::update_report::UpdateResult;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Cờ dòng lệnh của chế độ updater (định nghĩa chung ở commands::admin).
pub use commands::admin::SELF_UPDATE_ARG;

/// File yêu cầu cập nhật do router ghi (cùng tên supervisor đọc).
const REQUEST_FILE: &str = "data/update-request.json";
/// File kết quả cập nhật mà bot mới đọc khi khởi động.
const RESULT_FILE: &str = "data/update-result.json";
/// Log của updater (append, gitignored qua `data/*`).
const LOG_FILE: &str = "self-update.log";

/// Timeout mặc định cho `git pull` / `cargo build` (giây) — khớp supervisor.
const PULL_TIMEOUT_SECS: u64 = 120;
const BUILD_TIMEOUT_SECS: u64 = 600;
/// Chờ bot cũ thoát tối đa bao lâu trước khi exec lại bot mới (giây).
/// Bot hẹn thoát 1.5s sau ack nên gần như luôn xong ngay; timeout chỉ
/// là chặn trên — nếu bot cũ vẫn sống sau đó thì updater vẫn exec
/// (log cảnh báo) chứ không kẹt mãi.
const WAIT_PARENT_EXIT_TIMEOUT_SECS: u64 = 30;

/// Mili-giây hiện tại (epoch Unix).
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Ghi 1 dòng log ra stderr (hiện trên terminal của user vì updater
/// inherit stdout/stderr của bot) và append vào `data/self-update.log`
/// (best-effort — ghi log lỗi thì bỏ qua, không làm hỏng cập nhật).
fn log_line(repo_dir: &Path, msg: &str) {
    eprintln!("[self-update] {msg}");
    let dir = repo_dir.join("data");
    if std::fs::create_dir_all(&dir).is_ok() {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join(LOG_FILE))
        {
            let _ = writeln!(f, "[{}] {msg}", now_millis());
        }
    }
}

/// Đúng khi argv là lời gọi updater: `argv[1] == --jt-self-update`.
pub fn is_self_update_invocation(args: &[String]) -> bool {
    args.get(1).map(|a| a == SELF_UPDATE_ARG).unwrap_or(false)
}

/// Parse argv của updater: `john-tran --jt-self-update <repo_dir>
/// [-- <argv gốc của bot>]`. Trả `None` khi không phải lời gọi updater
/// hoặc thiếu `<repo_dir>`. `<repo_dir>` tương đối thì tính từ cwd.
/// Phần sau `--` (nếu có) là argv để exec lại bot mới.
pub fn parse_self_update_args(args: &[String]) -> Option<(PathBuf, Vec<String>)> {
    if !is_self_update_invocation(args) {
        return None;
    }
    let repo_raw = args.get(2)?.trim();
    if repo_raw.is_empty() {
        return None;
    }
    let mut repo_dir = PathBuf::from(repo_raw);
    if repo_dir.is_relative() {
        if let Ok(cwd) = std::env::current_dir() {
            repo_dir = cwd.join(repo_dir);
        }
    }
    let mut bot_args: Vec<String> = Vec::new();
    if let Some(sep) = args.iter().position(|a| a == "--") {
        bot_args.extend_from_slice(&args[sep + 1..]);
    }
    Some((repo_dir, bot_args))
}

/// Chuẩn hoá đường dẫn theo từ: bỏ `.`, rút gọn `..` với thành phần
/// trước đó (không chạm filesystem) — cùng cách supervisor so sánh
/// `BOT_BIN` với thư mục target dù một bên viết `../johntran-target`.
pub fn normalize_lexical(p: &Path) -> PathBuf {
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

/// Thư mục target của cargo cho repo này: `CARGO_TARGET_DIR` (nếu đặt),
/// rồi `target-dir` trong `repo/.cargo/config.toml`, rồi mặc định của
/// supervisor `repo/../johntran-target`, cuối cùng `repo/target`.
/// Dùng để xét binary đang chạy có phải do cargo build ra không.
pub fn cargo_target_dirs(repo_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(v) = std::env::var("CARGO_TARGET_DIR") {
        let v = v.trim().to_string();
        if !v.is_empty() {
            let p = PathBuf::from(&v);
            dirs.push(if p.is_absolute() {
                p
            } else {
                std::env::current_dir()
                    .unwrap_or_else(|_| PathBuf::from("."))
                    .join(p)
            });
        }
    }
    if let Ok(text) = std::fs::read_to_string(repo_dir.join(".cargo").join("config.toml")) {
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("target-dir") {
                if let Some(eq) = rest.find('=') {
                    let val = rest[eq + 1..]
                        .trim()
                        .trim_matches(|c| c == '"' || c == '\'');
                    if !val.is_empty() {
                        let p = PathBuf::from(val);
                        dirs.push(if p.is_absolute() {
                            p
                        } else {
                            repo_dir.join(p)
                        });
                    }
                }
            }
        }
    }
    dirs.push(normalize_lexical(&repo_dir.join("../johntran-target")));
    dirs.push(repo_dir.join("target"));
    dirs.into_iter().map(|d| normalize_lexical(&d)).collect()
}

/// Binary đang chạy có phải do cargo build ra trong thư mục target của
/// repo không (khớp `bot_is_cargo_built` của supervisor). Chỉ khi đúng
/// thì build sau pull mới đổi được binary đang chạy.
pub fn is_cargo_built_bin(bot_bin: &Path, repo_dir: &Path) -> bool {
    let bin = normalize_lexical(bot_bin);
    cargo_target_dirs(repo_dir)
        .iter()
        .any(|d| bin.starts_with(d))
}

/// Tên binary của tool ngoài: `GIT_BIN`/`CARGO_BIN`, fallback `JT_*`
/// (cùng tên env supervisor dùng), mặc định `git` / `cargo`.
fn tool_bin(new_name: &str, default: &str) -> String {
    std::env::var(new_name)
        .or_else(|_| std::env::var(format!("JT_{new_name}")))
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default.to_string())
}

fn env_secs(name: &str, default: u64) -> Duration {
    std::env::var(name)
        .or_else(|_| std::env::var(format!("JT_{name}")))
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v > 0)
        .map(Duration::from_secs)
        .unwrap_or_else(|| Duration::from_secs(default))
}

// ---------------------------------------------------------------------------
// Chạy lệnh ngoài (git / cargo) với timeout — bản sync của
// supervisor::run_command: output ra file tạm (không dùng pipe, tránh
// deadlock khi cargo build in nhiều hơn pipe buffer).
// ---------------------------------------------------------------------------

struct CmdOutput {
    stdout: String,
    stderr: String,
    success: bool,
}

fn run_command(
    program: &str,
    args: &[&str],
    cwd: &Path,
    timeout: Duration,
) -> Result<CmdOutput, String> {
    let tag = format!("su-{}-{}", std::process::id(), now_millis());
    let out_path = std::env::temp_dir().join(format!("{tag}.out.log"));
    let err_path = std::env::temp_dir().join(format!("{tag}.err.log"));
    let out_file = std::fs::File::create(&out_path)
        .map_err(|e| format!("không tạo được file tạm output: {e}"))?;
    let err_file = std::fs::File::create(&err_path)
        .map_err(|e| format!("không tạo được file tạm output: {e}"))?;
    let mut cmd = Command::new(program);
    cmd.args(args)
        .current_dir(cwd)
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file));
    // Không cho git hỏi mật khẩu tương tác — fail nhanh thay vì treo.
    if program == "git" || program.ends_with("/git") {
        cmd.env("GIT_TERMINAL_PROMPT", "0");
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("không chạy được `{program}`: {e}"))?;
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = std::fs::remove_file(&out_path);
                    let _ = std::fs::remove_file(&err_path);
                    return Err(format!(
                        "hết thời gian chờ ({timeout:?}) khi chạy `{program} {}`",
                        args.join(" ")
                    ));
                }
                std::thread::sleep(Duration::from_millis(100));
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
        success: status.success(),
    })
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
// Git — khớp supervisor (git_rev_parse_head / git_pull /
// git_dirty_files / git_discard_file / git_changed_files).
// ---------------------------------------------------------------------------

fn git_rev_parse_head(git_bin: &str, repo_dir: &Path) -> Result<String, String> {
    let out = run_command(
        git_bin,
        &["rev-parse", "HEAD"],
        repo_dir,
        Duration::from_secs(30),
    )?;
    if !out.success {
        return Err(format!(
            "git rev-parse HEAD thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(out.stdout.trim().to_string())
}

fn git_pull(git_bin: &str, repo_dir: &Path, timeout: Duration) -> Result<(), String> {
    let out = run_command(git_bin, &["pull"], repo_dir, timeout)?;
    if !out.success {
        return Err(format!(
            "git pull thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 800)
        ));
    }
    Ok(())
}

/// File bẩn trong repo (`git status --porcelain`, mỗi dòng 1 file).
fn git_dirty_files(git_bin: &str, repo_dir: &Path) -> Result<Vec<String>, String> {
    let out = run_command(
        git_bin,
        &["status", "--porcelain"],
        repo_dir,
        Duration::from_secs(30),
    )?;
    if !out.success {
        return Err(format!(
            "git status thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(out
        .stdout
        .lines()
        .filter_map(|l| l.get(3..).map(|p| p.trim().to_string()))
        .filter(|p| !p.is_empty())
        .collect())
}

fn git_discard_file(git_bin: &str, repo_dir: &Path, path: &str) -> Result<(), String> {
    let out = run_command(
        git_bin,
        &["checkout", "--", path],
        repo_dir,
        Duration::from_secs(30),
    )?;
    if !out.success {
        return Err(format!(
            "git checkout -- {path} thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(())
}

/// Đếm file đổi giữa 2 commit (`git diff --name-only old new`).
fn git_changed_files(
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
    )?;
    if !out.success {
        return Err(format!(
            "git diff thất bại: {}",
            last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
        ));
    }
    Ok(count_changed_files(&out.stdout))
}

/// Đếm dòng không rỗng trong output `git diff --name-only`.
fn count_changed_files(diff_output: &str) -> usize {
    diff_output
        .lines()
        .filter(|l| !l.trim().is_empty())
        .count()
}

// ---------------------------------------------------------------------------
// Request / result — cùng shape với supervisor + update_report.rs.
// ---------------------------------------------------------------------------

/// Yêu cầu cập nhật do router ghi (đọc lỏng kiểu qua Value để file
/// cũ/thiếu field vẫn đọc được).
struct UpdateRequest {
    id: String,
    bot_name: String,
    thread_id: String,
    thread_type: i64,
    created_at: u64,
}

fn read_update_request(repo_dir: &Path) -> Option<UpdateRequest> {
    let text = std::fs::read_to_string(repo_dir.join(REQUEST_FILE)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let s = |k: &str| v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
    let n = |k: &str| v.get(k).and_then(|x| x.as_i64()).unwrap_or(0);
    let u = |k: &str| v.get(k).and_then(|x| x.as_u64()).unwrap_or(0);
    Some(UpdateRequest {
        id: s("id"),
        bot_name: s("botName"),
        thread_id: s("threadId"),
        thread_type: n("threadType"),
        created_at: u("createdAt"),
    })
}

/// Ghi `data/update-result.json` (atomic: file tạm + rename) rồi xóa
/// request cùng id — khớp `write_update_result` của supervisor.
fn write_update_result(repo_dir: &Path, result: &UpdateResult) -> std::io::Result<()> {
    let data = repo_dir.join("data");
    std::fs::create_dir_all(&data)?;
    let text = serde_json::to_string_pretty(result)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e))?;
    let tmp = data.join(format!(".update-result.{}.tmp", std::process::id()));
    std::fs::write(&tmp, format!("{text}\n"))?;
    std::fs::rename(&tmp, repo_dir.join(RESULT_FILE))?;
    if let Some(cur) = read_update_request(repo_dir) {
        if cur.id == result.id {
            let _ = std::fs::remove_file(repo_dir.join(REQUEST_FILE));
        }
    }
    Ok(())
}

fn build_result(
    req: &UpdateRequest,
    status: &str,
    updated: bool,
    old_sha: &str,
    new_sha: &str,
    changed_files: usize,
    error: &str,
    note: &str,
) -> UpdateResult {
    UpdateResult {
        id: req.id.clone(),
        bot_name: req.bot_name.clone(),
        thread_id: req.thread_id.clone(),
        thread_type: req.thread_type,
        created_at: req.created_at,
        status: status.to_string(),
        updated,
        old_sha: old_sha.to_string(),
        new_sha: new_sha.to_string(),
        changed_files,
        error: error.chars().take(700).collect(),
        completed_at: now_millis(),
        // Ghi chú thêm (format_update_report in thêm dòng "Ghi chú: ...").
        // Dùng cho trường hợp tự bỏ Cargo.lock bẩn (khớp supervisor).
        note: note.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Điểm vào: làm cập nhật rồi exec lại bot — KHÔNG trả về.
// ---------------------------------------------------------------------------

/// Chạy toàn bộ cập nhật rồi exec lại binary bot (mới hoặc cũ) với
/// `bot_args`. Hàm này không bao giờ trả về: thành công thì `exec`
/// thay process, exec lỗi thì `exit(1)`.
pub fn run_self_update(repo_dir: &Path, bot_args: &[String]) -> ! {
    let git_bin = tool_bin("GIT_BIN", "git");
    let cargo_bin = tool_bin("CARGO_BIN", "cargo");
    let pull_timeout = env_secs("SUPERVISOR_PULL_TIMEOUT_SECS", PULL_TIMEOUT_SECS);
    let build_timeout = env_secs("SUPERVISOR_BUILD_TIMEOUT_SECS", BUILD_TIMEOUT_SECS);
    let bot_bin = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("john-tran"));
    // Pid bot cũ lúc spawn — đọc ngay từ đầu: bot hẹn thoát 1.5s sau
    // ack, còn updater pull/build mất lâu hơn nhiều, nhưng đường lỗi
    // nhanh (vd git pull fail ngay) có thể exec lại khi bot cũ chưa
    // thoát → 2 bot cùng login. exec_bot chờ pid này thoát trước.
    let parent_pid = parent_pid();
    log_line(
        repo_dir,
        &format!("bắt đầu cập nhật trực tiếp: repo={repo_dir:?} bot={bot_bin:?}"),
    );

    let request = read_update_request(repo_dir);
    if request.is_none() {
        log_line(
            repo_dir,
            "cảnh báo: không thấy data/update-request.json — vẫn git pull, không có file kết quả để báo",
        );
    }

    // Helper: ghi result (nếu có request) rồi exec lại bot cũ/mới.
    // `exec_bot` là đường ra duy nhất — bot luôn lên lại sau /update.
    let finish = |repo_dir: &Path,
                  req: Option<&UpdateRequest>,
                  result: Option<UpdateResult>,
                  bot_bin: &Path,
                  bot_args: &[String]|
     -> ! {
        if let (Some(req), Some(result)) = (req, result) {
            if let Err(e) = write_update_result(repo_dir, &result) {
                log_line(
                    repo_dir,
                    &format!("không ghi được data/update-result.json: {e}"),
                );
            } else {
                log_line(
                    repo_dir,
                    &format!(
                        "đã ghi kết quả cập nhật (status={}, updated={}) cho thread {}",
                        result.status, result.updated, req.thread_id
                    ),
                );
            }
        }
        exec_bot(bot_bin, bot_args, parent_pid);
    };

    let req = match request {
        Some(r) => r,
        None => {
            // Không có request thì vẫn pull + build + exec, chỉ là
            // không có nơi nào để báo kết quả về.
            let outcome = do_pull_and_build(repo_dir, &git_bin, &cargo_bin, pull_timeout, build_timeout, &bot_bin);
            log_line(repo_dir, &format!("cập nhật xong (không có request): {outcome}"));
            exec_bot(&bot_bin, bot_args, parent_pid);
        }
    };

    let old_sha = git_rev_parse_head(&git_bin, repo_dir).unwrap_or_default();
    // Ghi chú kèm vào kết quả (bot mới in thêm dòng "Ghi chú: ..." khi
    // báo về nhóm) — vd đã tự bỏ Cargo.lock bẩn (khớp supervisor).
    let mut note = String::new();

    // Cargo.lock hay bị cargo sửa lúc build trên máy nên `git pull` hay
    // kẹt ở đúng file này — chỉ file này bẩn thì tự bỏ rồi pull tiếp.
    // File khác bẩn → DỪNG, báo lỗi, exec lại bot cũ (khớp supervisor).
    match git_dirty_files(&git_bin, repo_dir) {
        Ok(dirty) if !dirty.is_empty() => {
            if dirty.iter().all(|f| f == "Cargo.lock") {
                log_line(
                    repo_dir,
                    "Cargo.lock bẩn (do cargo sửa lúc build) — tự bỏ thay đổi rồi pull tiếp",
                );
                if let Err(e) = git_discard_file(&git_bin, repo_dir, "Cargo.lock") {
                    let result =
                        build_result(&req, "failed", false, &old_sha, &old_sha, 0, &e, &note);
                    finish(repo_dir, Some(&req), Some(result), &bot_bin, bot_args);
                }
                note = "Đã tự bỏ thay đổi local ở Cargo.lock (do cargo sửa lúc build) rồi kéo code mới."
                    .to_string();
            } else {
                let list = dirty.join(", ");
                let e = format!(
                    "Không pull được: thư mục repo còn thay đổi chưa commit: {list}. Hãy commit hoặc bỏ thay đổi rồi chạy /update lại."
                );
                log_line(repo_dir, &e);
                let result =
                    build_result(&req, "failed", false, &old_sha, &old_sha, 0, &e, &note);
                finish(repo_dir, Some(&req), Some(result), &bot_bin, bot_args);
            }
        }
        Ok(_) => {}
        Err(e) => {
            log_line(
                repo_dir,
                &format!("không kiểm tra được file bẩn: {e} — vẫn thử git pull"),
            );
        }
    }

    if let Err(e) = git_pull(&git_bin, repo_dir, pull_timeout) {
        log_line(repo_dir, &format!("git pull thất bại: {e}"));
        let result = build_result(&req, "failed", false, &old_sha, &old_sha, 0, &e, &note);
        finish(repo_dir, Some(&req), Some(result), &bot_bin, bot_args);
    }
    log_line(repo_dir, "git pull xong");
    let new_sha = git_rev_parse_head(&git_bin, repo_dir).unwrap_or_else(|_| old_sha.clone());
    let updated = !old_sha.is_empty() && new_sha != old_sha;
    let changed_files = if updated {
        git_changed_files(&git_bin, repo_dir, &old_sha, &new_sha)
            .unwrap_or_else(|e| {
                log_line(repo_dir, &format!("không đếm được file đổi: {e}"));
                0
            })
    } else {
        0
    };

    // Code đổi + binary do cargo build trong repo → build TRƯỚC khi ghi
    // result success: build hỏng thì result phải là failed.
    if updated && is_cargo_built_bin(&bot_bin, repo_dir) {
        log_line(
            repo_dir,
            "code đã đổi — build lại bot (cargo build --release, gồm cả supervisor)...",
        );
        match run_command(
            &cargo_bin,
            &["build", "--release"],
            repo_dir,
            build_timeout,
        ) {
            Ok(out) if out.success => {
                log_line(repo_dir, "build xong — khởi động lại bot bằng binary mới");
            }
            Ok(out) => {
                let e = format!(
                    "cargo build thất bại: {}",
                    last_chars(&format!("{}{}", out.stdout, out.stderr), 800)
                );
                log_line(
                    repo_dir,
                    &format!("{e} — khởi động lại bằng binary cũ, bot sẽ báo lỗi về nhóm"),
                );
                let result =
                    build_result(&req, "failed", false, &old_sha, &old_sha, changed_files, &e, &note);
                finish(repo_dir, Some(&req), Some(result), &bot_bin, bot_args);
            }
            Err(e) => {
                log_line(
                    repo_dir,
                    &format!("{e} — khởi động lại bằng binary cũ, bot sẽ báo lỗi về nhóm"),
                );
                let result =
                    build_result(&req, "failed", false, &old_sha, &old_sha, changed_files, &e, &note);
                finish(repo_dir, Some(&req), Some(result), &bot_bin, bot_args);
            }
        }
    } else if updated {
        log_line(
            repo_dir,
            "bot chạy bằng binary ngoài target/ — bỏ qua bước build, khởi động lại bằng binary cũ (cần build tay nếu muốn dùng code mới)",
        );
    }

    let result = build_result(
        &req,
        "success",
        updated,
        &old_sha,
        &new_sha,
        changed_files,
        "",
        &note,
    );
    finish(repo_dir, Some(&req), Some(result), &bot_bin, bot_args);
}

/// Pull + build khi không có request (không cần báo cáo): trả tóm tắt
/// để log. Lỗi ở bước nào thì dừng ở đó — bot cũ vẫn được exec lại
/// bởi nơi gọi.
fn do_pull_and_build(
    repo_dir: &Path,
    git_bin: &str,
    cargo_bin: &str,
    pull_timeout: Duration,
    build_timeout: Duration,
    bot_bin: &Path,
) -> String {
    let old_sha = git_rev_parse_head(git_bin, repo_dir).unwrap_or_default();
    if let Err(e) = git_pull(git_bin, repo_dir, pull_timeout) {
        return format!("git pull thất bại: {e}");
    }
    let new_sha = git_rev_parse_head(git_bin, repo_dir).unwrap_or_else(|_| old_sha.clone());
    let updated = !old_sha.is_empty() && new_sha != old_sha;
    if updated && is_cargo_built_bin(bot_bin, repo_dir) {
        match run_command(cargo_bin, &["build", "--release"], repo_dir, build_timeout) {
            Ok(out) if out.success => "pull + build xong".to_string(),
            Ok(out) => format!(
                "cargo build thất bại: {}",
                last_chars(&format!("{}{}", out.stdout, out.stderr), 300)
            ),
            Err(e) => e,
        }
    } else if updated {
        "pull xong, bỏ qua build (binary ngoài target/)".to_string()
    } else {
        "đã ở bản mới nhất".to_string()
    }
}

/// Pid của bot cũ (cha của updater lúc spawn). `None` khi không xác
/// định được (non-Unix) hoặc khi bot đã thoát trước khi updater đọc
/// (đã reparent về pid 1) — khi đó không cần chờ gì nữa.
#[cfg(unix)]
fn parent_pid() -> Option<u32> {
    let pid = std::os::unix::process::parent_id();
    if pid <= 1 {
        None
    } else {
        Some(pid)
    }
}

#[cfg(not(unix))]
fn parent_pid() -> Option<u32> {
    None
}

/// Tiến trình `pid` còn sống không (Unix: `kill -0 <pid>` bằng binary
/// `kill` trên PATH — có sẵn trên macOS/Linux, không cần dep mới).
/// `kill -0` trả 0 → còn sống; khác 0 → đã chết. Không chạy được
/// `kill` → coi như còn sống để phía gọi đợi hết timeout rồi quyết định.
#[cfg(unix)]
fn pid_alive(pid: u32) -> bool {
    match Command::new("kill")
        .arg("-0")
        .arg(pid.to_string())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) => status.success(),
        Err(_) => true,
    }
}

/// Đợi `pid` thoát, tối đa `timeout`; trả true nếu đã thoát.
/// Non-Unix: ngủ 5s rồi coi như thoát (bot hẹn thoát 1.5s sau ack
/// nên gần như luôn đúng).
fn wait_pid_exit(pid: u32, timeout: Duration) -> bool {
    #[cfg(not(unix))]
    {
        std::thread::sleep(Duration::from_secs(5).min(timeout));
        return true;
    }
    #[cfg(unix)]
    {
        let deadline = Instant::now() + timeout;
        loop {
            if !pid_alive(pid) {
                return true;
            }
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Exec lại binary bot với `bot_args`, giữ nguyên cwd/env của updater
/// (= cwd/env của bot cũ, để config.toml tương đối vẫn đọc đúng).
/// Unix: `exec` thay luôn process. Nền tảng khác: spawn rồi exit(0).
/// Exec/spawn lỗi thì exit(1) — không còn đường nào lên lại được.
fn exec_bot(bot_bin: &Path, bot_args: &[String], parent_pid: Option<u32>) -> ! {
    // Chờ bot cũ thoát hẳn rồi mới exec bot mới — nếu không, đường
    // lỗi nhanh (pull/build fail trong <1.5s) sẽ chạy 2 bot cùng lúc.
    // Bot hẹn thoát 1.5s sau ack nên chờ này gần như tức thì.
    if let Some(pid) = parent_pid {
        if !wait_pid_exit(pid, Duration::from_secs(WAIT_PARENT_EXIT_TIMEOUT_SECS)) {
            eprintln!(
                "[self-update] cảnh báo: bot cũ (pid {pid}) vẫn chưa thoát sau \
                 {WAIT_PARENT_EXIT_TIMEOUT_SECS}s — vẫn exec lại bot mới"
            );
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let err = Command::new(bot_bin).args(bot_args).exec();
        eprintln!("[self-update] không exec lại được bot {bot_bin:?}: {err}");
        std::process::exit(1);
    }
    #[cfg(not(unix))]
    {
        match Command::new(bot_bin)
            .args(bot_args)
            .stdin(Stdio::null())
            .spawn()
        {
            Ok(_) => std::process::exit(0),
            Err(e) => {
                eprintln!("[self-update] không chạy lại được bot {bot_bin:?}: {e}");
                std::process::exit(1);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_report::{read_pending_update_report, result_path};
    use std::sync::atomic::{AtomicU64, Ordering};

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parse_dung_co_ban_va_argv_goc() {
        let (repo, bot) = parse_self_update_args(&args(&[
            "john-tran",
            "--jt-self-update",
            "/tmp/repo",
        ]))
        .unwrap();
        assert_eq!(repo, PathBuf::from("/tmp/repo"));
        assert!(bot.is_empty());

        let (repo, bot) = parse_self_update_args(&args(&[
            "john-tran",
            "--jt-self-update",
            "/tmp/repo",
            "--",
            "--config",
            "custom.toml",
        ]))
        .unwrap();
        assert_eq!(repo, PathBuf::from("/tmp/repo"));
        assert_eq!(bot, vec!["--config".to_string(), "custom.toml".to_string()]);
    }

    #[test]
    fn parse_khong_phai_updater_tra_none() {
        assert!(parse_self_update_args(&args(&["john-tran"])).is_none());
        assert!(parse_self_update_args(&args(&["john-tran", "--help"])).is_none());
        // Cờ có nhưng thiếu repo_dir → None (main báo usage, exit 2).
        assert!(parse_self_update_args(&args(&["john-tran", "--jt-self-update"])).is_none());
        assert!(parse_self_update_args(&args(&[
            "john-tran",
            "--jt-self-update",
            "   "
        ]))
        .is_none());
        assert!(is_self_update_invocation(&args(&[
            "john-tran",
            "--jt-self-update",
            "/tmp/repo"
        ])));
        assert!(!is_self_update_invocation(&args(&["john-tran"])));
    }

    #[test]
    fn cargo_target_dir_mac_cua_user() {
        // Repo ~/JOHNTRAN-RS + .cargo/config.toml target-dir
        // "../johntran-target" → binary ../johntran-target/release/john-tran
        // phải được coi là cargo-built.
        let repo = PathBuf::from("/Users/devtran/JOHNTRAN-RS");
        let bin = PathBuf::from("/Users/devtran/johntran-target/release/john-tran");
        assert!(is_cargo_built_bin(&bin, &repo));
        assert!(is_cargo_built_bin(
            &PathBuf::from("/Users/devtran/JOHNTRAN-RS/target/release/john-tran"),
            &repo
        ));
        assert!(!is_cargo_built_bin(
            &PathBuf::from("/usr/local/bin/john-tran"),
            &repo
        ));
        assert!(!is_cargo_built_bin(
            &PathBuf::from("/Users/devtran/johntran-target/release/john-tran-supervisor"),
            &PathBuf::from("/tmp/repo-khac")
        ));
    }

    #[test]
    fn dem_file_doi_theo_diff() {
        assert_eq!(count_changed_files("a.rs\nb.rs\n"), 2);
        assert_eq!(count_changed_files("a.rs\n\nb.rs\n"), 2);
        assert_eq!(count_changed_files(""), 0);
        assert_eq!(count_changed_files("\n\n"), 0);
    }

    #[test]
    fn pid_alive_va_wait_pid_exit() {
        // Pid của chính process test còn sống; pid không tồn tại đã chết.
        // Dùng 999999 (pid chết thực tế) thay vì u32::MAX: `kill -0
        // 4294967295` trả exit 0 trên procps Linux (pid vượt PID_MAX),
        // trong khi `kill -0 999999` trả exit 1 đúng.
        const DEAD_PID: u32 = 999999;
        assert!(pid_alive(std::process::id()));
        assert!(!pid_alive(DEAD_PID));
        assert!(wait_pid_exit(DEAD_PID, Duration::from_secs(5)));
        // Pid đang sống thì wait hết timeout (ngắn) trả false.
        assert!(!wait_pid_exit(
            std::process::id(),
            Duration::from_millis(200)
        ));
    }

    fn test_dir(name: &str) -> PathBuf {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "jt-selfupd-test-{}-{}-{}",
            std::process::id(),
            n,
            name
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        dir
    }

    fn sample_req() -> UpdateRequest {
        UpdateRequest {
            id: "req-9".to_string(),
            bot_name: "TestBot".to_string(),
            thread_id: "777".to_string(),
            thread_type: 1,
            created_at: 1_700_000_000_000,
        }
    }

    #[test]
    fn result_updater_ghi_bot_moi_doc_duoc_va_bao_dung() {
        // Hợp đồng quan trọng nhất: result do updater ghi phải được
        // update_report.rs (đường main.rs đọc khi boot) chấp nhận và
        // format đúng text báo về nhóm.
        let dir = test_dir("roundtrip");
        let req = sample_req();
        // Ghi request trước (như router làm) để kiểm tra ghi result
        // xong thì request cùng id bị xóa (khớp supervisor).
        std::fs::write(
            dir.join(REQUEST_FILE),
            serde_json::to_string_pretty(&serde_json::json!({
                "id": req.id, "botName": req.bot_name, "threadId": req.thread_id,
                "threadType": req.thread_type, "createdAt": req.created_at,
            }))
            .unwrap(),
        )
        .unwrap();
        let r = build_result(&req, "success", true, &"a".repeat(40), &"b".repeat(40), 3, "", "");
        write_update_result(&dir, &r).unwrap();
        // Request cùng id đã bị xóa khi ghi result (khớp supervisor).
        assert!(!dir.join(REQUEST_FILE).exists());
        let got = read_pending_update_report(&dir, "TestBot").unwrap();
        assert_eq!(got.thread_id, "777");
        assert_eq!(got.thread_type, 1);
        assert!(got.text.contains("CẬP NHẬT JOHNTRAN-RS THÀNH CÔNG"));
        assert!(got.text.contains("Phiên bản cũ: aaaaaaa"));
        assert!(got.text.contains("Phiên bản mới: bbbbbbb"));
        assert!(got.text.contains("Số file thay đổi: 3"));
        assert!(!result_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn result_that_bai_ghi_dung_dang() {
        let dir = test_dir("failed");
        let req = sample_req();
        let r = build_result(
            &req,
            "failed",
            false,
            &"a".repeat(40),
            &"a".repeat(40),
            0,
            "cargo build thất bại",
            "",
        );
        write_update_result(&dir, &r).unwrap();
        let got = read_pending_update_report(&dir, "TestBot").unwrap();
        assert!(got.text.contains("CẬP NHẬT JOHNTRAN-RS THẤT BẠI"));
        assert!(got.text.contains("Lý do: cargo build thất bại"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn git_rev_parse_va_diff_tren_repo_that() {
        // Cần git thật; không có thì bỏ qua (không fail oan trên máy lạ).
        if run_command("git", &["--version"], &std::env::temp_dir(), Duration::from_secs(10))
            .is_err()
        {
            return;
        }
        let dir = test_dir("gitrepo");
        let git = |args: &[&str]| run_command("git", args, &dir, Duration::from_secs(30)).unwrap();
        git(&["init", "-q"]);
        git(&["config", "user.name", "test"]);
        git(&["config", "user.email", "t@t"]);
        std::fs::write(dir.join("a.txt"), "v1\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "v1"]);
        let sha1 = git_rev_parse_head("git", &dir).unwrap();
        assert_eq!(sha1.len(), 40);
        std::fs::write(dir.join("a.txt"), "v2\n").unwrap();
        std::fs::write(dir.join("b.txt"), "new\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-qm", "v2"]);
        let sha2 = git_rev_parse_head("git", &dir).unwrap();
        assert_ne!(sha1, sha2);
        assert_eq!(git_changed_files("git", &dir, &sha1, &sha2).unwrap(), 2);
        assert!(git_dirty_files("git", &dir).unwrap().is_empty());
        std::fs::write(dir.join("a.txt"), "dirty\n").unwrap();
        assert_eq!(git_dirty_files("git", &dir).unwrap(), vec!["a.txt".to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
