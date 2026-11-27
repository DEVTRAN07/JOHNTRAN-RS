//! Điểm/sao game bền qua restart — implement `CaroUserStats` +
//! `NoituUserStats` trên file JSON.
//!
//! Trước đây adapter dùng `MemUserStats`/`MemNoituStats` (chỉ RAM):
//! restart bot là BXH về rỗng. Bản này ghi ra file JSON
//! `data/game_stats.json` (đổi được qua env `JT_GAME_STATS_FILE`),
//! theo đúng mẫu `MemTlmnWallet` (`data/tlmn_wallet.json`):
//! nạp khi dựng, ghi lại toàn bộ map mỗi lần `save`, file hỏng thì
//! giữ lại thành `<file>.corrupt.<unix-secs>` rồi bắt đầu map rỗng
//! (không ghi đè mất dữ liệu).
//!
//! Migration 1 lần từ dữ liệu JS cũ: nếu file game_stats chưa có mà
//! file store JS (`JT_DB_FILE` hoặc `data/store.json`) có record user
//! với `data.caro` / `data.noitu` thì đọc vào (chỉ đọc, không sửa
//! file store). Không có dữ liệu cũ thì bắt đầu rỗng như mọi người
//! chơi mới — đúng hành vi JS khi user chưa có `data.caro`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::caro_cmd::{CaroUserData, CaroUserStats};
use crate::noitu_cmd::{NoituUserData, NoituUserStats};

/// Đường dẫn mặc định của file điểm game.
pub const GAME_STATS_FILE: &str = "data/game_stats.json";
/// Env đổi đường dẫn file điểm game (test dùng file tạm).
pub const GAME_STATS_FILE_ENV: &str = "JT_GAME_STATS_FILE";
/// Env đường dẫn file store JS cũ (dùng cho migration 1 lần).
pub const GAME_STATS_STORE_FILE_ENV: &str = "JT_DB_FILE";
/// Đường dẫn mặc định của file store JS cũ.
pub const GAME_STATS_STORE_FILE: &str = "data/store.json";

/// Toàn bộ điểm game: sao Caro + điểm Nối Từ theo uid.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GameStatsFile {
    pub caro: HashMap<String, CaroUserData>,
    pub noitu: HashMap<String, NoituUserData>,
}

/// Store điểm game bền qua restart (file JSON + cache RAM).
#[derive(Debug, Default)]
pub struct PersistentGameStats {
    data: GameStatsFile,
    file: Option<PathBuf>,
}

impl PersistentGameStats {
    /// Chỉ RAM (test dùng).
    pub fn new() -> Self {
        Self::default()
    }

    /// Bền qua restart: nạp từ file nếu có (kèm migration JS cũ khi
    /// file chưa tồn tại), ghi lại mỗi lần save.
    pub fn with_file(path: impl Into<PathBuf>) -> Self {
        let store_path = std::env::var(GAME_STATS_STORE_FILE_ENV)
            .unwrap_or_else(|_| GAME_STATS_STORE_FILE.to_string());
        Self::with_file_and_store(path, Some(Path::new(&store_path)))
    }

    /// Như `with_file` nhưng chỉ đường dẫn file store JS cũ tường
    /// minh (test truyền file tạm; `None` = không migration).
    pub fn with_file_and_store(path: impl Into<PathBuf>, store_path: Option<&Path>) -> Self {
        let path = path.into();
        let existed = path.exists();
        let data = load_stats_file(&path);
        let mut stats = Self {
            data,
            file: Some(path),
        };
        if !existed {
            if let Some(store_path) = store_path {
                stats.migrate_from_js_store(store_path);
            }
        }
        stats
    }

    /// Bền với đường dẫn từ `JT_GAME_STATS_FILE`
    /// (mặc định `data/game_stats.json`).
    pub fn persisted() -> Self {
        let path =
            std::env::var(GAME_STATS_FILE_ENV).unwrap_or_else(|_| GAME_STATS_FILE.to_string());
        Self::with_file(path)
    }

    /// Ghi toàn bộ map ra file JSON. Trả false khi ghi lỗi.
    /// `file = None` (chỉ RAM) thì luôn true — không có gì để ghi.
    fn persist(&self) -> bool {
        let Some(path) = &self.file else {
            return true;
        };
        let Ok(json) = serde_json::to_string(&self.data) else {
            return false;
        };
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() && std::fs::create_dir_all(parent).is_err() {
                return false;
            }
        }
        std::fs::write(path, json).is_ok()
    }

    /// Migration 1 lần từ file store JS cũ (`data/store.json`): mỗi
    /// record user có `data.caro` / `data.noitu` thì đưa vào map.
    /// Chỉ đọc file store, không sửa nó; record nào parse lỗi thì bỏ qua.
    fn migrate_from_js_store(&mut self, path: &Path) {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return;
        };
        // JsonStore lưu map key -> chuỗi JSON (mỗi value là 1 JSON string).
        let Ok(top) = serde_json::from_str::<HashMap<String, String>>(&raw) else {
            return;
        };
        for (uid, value) in top {
            let Ok(record) = serde_json::from_str::<serde_json::Value>(&value) else {
                continue;
            };
            // Record JS: {data: {caro, noitu}} (Users.setData) hoặc
            // thẳng {caro, noitu} — chấp nhận cả 2.
            let data = record.get("data").unwrap_or(&record);
            let Some(data) = data.as_object() else {
                continue;
            };
            if let Some(caro) = data.get("caro") {
                if let Ok(parsed) = serde_json::from_value::<CaroUserData>(caro.clone()) {
                    if parsed != CaroUserData::default() {
                        self.data.caro.insert(uid.clone(), parsed);
                    }
                }
            }
            if let Some(noitu) = data.get("noitu") {
                if let Ok(parsed) = serde_json::from_value::<NoituUserData>(noitu.clone()) {
                    if parsed.points > 0.0 || !parsed.modes.is_empty() {
                        self.data.noitu.insert(uid.clone(), parsed);
                    }
                }
            }
        }
        if !self.data.caro.is_empty() || !self.data.noitu.is_empty() {
            let _ = self.persist();
        }
    }
}

/// Nạp map điểm từ file JSON; file thiếu → rỗng; file hỏng → giữ lại
/// bản hỏng thành `<file>.corrupt.<unix-secs>` rồi trả rỗng.
fn load_stats_file(path: &Path) -> GameStatsFile {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return GameStatsFile::default();
    };
    match serde_json::from_str(&raw) {
        Ok(data) => data,
        Err(_) => {
            let secs = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let backup = path.with_extension(format!("corrupt.{secs}"));
            let _ = std::fs::rename(path, backup);
            GameStatsFile::default()
        }
    }
}

impl CaroUserStats for PersistentGameStats {
    fn load(&mut self, uid: &str) -> CaroUserData {
        self.data.caro.get(uid).cloned().unwrap_or_default()
    }
    fn save(&mut self, uid: &str, data: &CaroUserData) {
        let old = self.data.caro.insert(uid.to_string(), data.clone());
        if self.file.is_some() && !self.persist() {
            // Ghi đĩa lỗi: hoàn lại RAM để file và RAM không lệch
            // (cùng mẫu `MemTlmnWallet::save`).
            match old {
                Some(prev) => {
                    self.data.caro.insert(uid.to_string(), prev);
                }
                None => {
                    self.data.caro.remove(uid);
                }
            }
        }
    }
    fn all(&mut self) -> Vec<(String, CaroUserData)> {
        self.data
            .caro
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

impl NoituUserStats for PersistentGameStats {
    fn load(&mut self, uid: &str) -> NoituUserData {
        self.data.noitu.get(uid).cloned().unwrap_or_default()
    }
    fn save(&mut self, uid: &str, data: &NoituUserData) -> bool {
        let old = self.data.noitu.insert(uid.to_string(), data.clone());
        if self.file.is_some() && !self.persist() {
            match old {
                Some(prev) => {
                    self.data.noitu.insert(uid.to_string(), prev);
                }
                None => {
                    self.data.noitu.remove(uid);
                }
            }
            return false;
        }
        true
    }
    fn all(&mut self) -> Vec<(String, NoituUserData)> {
        self.data
            .noitu
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect()
    }
}

/// Store điểm game toàn cục (một instance duy nhất cho cả process),
/// dùng cho đường `fun::caro`/`fun::noitu` — thay `mem_user_stats()` /
/// `mem_noitu_stats()` (chỉ RAM) để sao/điểm bền qua restart.
pub fn persistent_game_stats() -> &'static Mutex<PersistentGameStats> {
    static STATS: std::sync::OnceLock<std::sync::Mutex<PersistentGameStats>> =
        std::sync::OnceLock::new();
    STATS.get_or_init(|| Mutex::new(PersistentGameStats::persisted()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caro::Mode;
    use crate::caro_cmd::{apply_game_result, GameResult};
    use crate::noitu_cmd::add_score_to_profile;
    use std::sync::atomic::{AtomicU64, Ordering};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_path(name: &str) -> PathBuf {
        let n = COUNTER.fetch_add(1, Ordering::SeqCst);
        let dir = std::env::temp_dir().join(format!(
            "game-stats-test-{}-{name}-{n}",
            std::process::id()
        ));
        let _ = std::fs::create_dir_all(&dir);
        dir.join("game_stats.json")
    }

    #[test]
    fn sao_caro_va_diem_noitu_ben_qua_nap_lai_file() {
        let path = temp_path("reload");
        let mut stats = PersistentGameStats::with_file(&path);
        let mut caro = CaroUserData::default();
        caro.name = "Quang".to_string();
        apply_game_result(&mut caro, Mode::Solo, GameResult::Win, 1_795_000_000_000);
        apply_game_result(&mut caro, Mode::Solo, GameResult::Win, 1_795_000_000_000);
        CaroUserStats::save(&mut stats, "u1", &caro);
        let mut noitu = NoituUserData::default();
        noitu.name = "Quang".to_string();
        add_score_to_profile(&mut noitu, 5.0, "solo", "2026-11", false, true);
        assert!(NoituUserStats::save(&mut stats, "u1", &noitu));

        // Nạp lại từ file như bot restart: sao/điểm còn nguyên.
        let mut reloaded = PersistentGameStats::with_file(&path);
        let back_caro = CaroUserStats::load(&mut reloaded, "u1");
        assert_eq!(back_caro.stars, 4);
        assert_eq!(back_caro.solo.wins, 2);
        let back_noitu = NoituUserStats::load(&mut reloaded, "u1");
        assert_eq!(back_noitu.points, 5.0);
        assert_eq!(back_noitu.bot_wins, 1.0);
        assert_eq!(CaroUserStats::all(&mut reloaded).len(), 1);
        assert_eq!(NoituUserStats::all(&mut reloaded).len(), 1);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn file_hong_giu_lai_ban_hong_va_bat_dau_rong() {
        let path = temp_path("corrupt");
        std::fs::write(&path, "{khong phai json").unwrap();
        let mut stats = PersistentGameStats::with_file(&path);
        assert_eq!(CaroUserStats::load(&mut stats, "u1"), CaroUserData::default());
        // Bản hỏng được giữ lại, không bị ghi đè mất.
        let parent = path.parent().unwrap();
        let kept = std::fs::read_dir(parent)
            .unwrap()
            .filter_map(|e| e.ok())
            .any(|e| e.file_name().to_string_lossy().contains("corrupt."));
        assert!(kept);
        let _ = std::fs::remove_dir_all(parent);
    }

    #[test]
    fn migration_doc_du_lieu_js_cu_tu_store_json() {
        let dir = std::env::temp_dir().join(format!(
            "game-stats-test-{}-migrate-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = std::fs::create_dir_all(&dir);
        let store_path = dir.join("store.json");
        let stats_path = dir.join("game_stats.json");
        // Record JS: key uid -> chuỗi JSON {data: {caro, noitu}}.
        let record = serde_json::json!({
            "data": {
                "caro": {"name": "Cu", "stars": 6, "solo": {"points": 4, "wins": 2, "losses": 0, "draws": 0, "games": 2}, "pvp": {"points": 0, "wins": 0, "losses": 0, "draws": 0, "games": 0}, "months": {}},
                "noitu": {"name": "Cu", "points": 12.0, "moves": 12.0, "botWins": 1.0, "modes": {"solo": 12.0}, "months": {}}
            }
        });
        let mut top = HashMap::new();
        top.insert("u9".to_string(), serde_json::to_string(&record).unwrap());
        std::fs::write(&store_path, serde_json::to_string(&top).unwrap()).unwrap();
        let mut stats =
            PersistentGameStats::with_file_and_store(&stats_path, Some(&store_path));
        assert_eq!(CaroUserStats::load(&mut stats, "u9").stars, 6);
        assert_eq!(NoituUserStats::load(&mut stats, "u9").points, 12.0);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
