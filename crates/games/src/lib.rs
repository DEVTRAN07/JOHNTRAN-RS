//! games — state machine cho 4 game có state: caro, noitu, sam, tlmn.
//!
//! Port từ bản JS (`plugins/commands/{caro,noitu,sam,tlmn}.js`) và logic
//! Rust đã có sẵn trong `native/game-core-rs` (caro/noitu/sam/tlmn engine +
//! service). Luật chơi, mã lỗi và câu chữ trả lời giữ y hệt bản JS.
//!
//! Một phòng game = một state gắn với `thread_id`, lưu trong bộ nhớ
//! (`HashMap<thread_id, …>` sau `Mutex`, xem [`Games`] / [`games()`]).
//! Đồng bộ state vào store (Supabase/JSON) là việc sau — CHƯA làm.
//! Canvas (canvas) và ví xu (wallet) cũng chưa nối vào đây:
//! - Canvas: fun.rs gửi text fallback (bàn cờ text / mã lá bài) như bản JS
//!   vẫn làm khi render canvas lỗi.
//! - Xu ảo: [`sam::Settlement`] / [`tlmn::Settlement`] chỉ tính sổ
//!   (transfers + net theo từng uid); việc trừ/cộng ghi vào ví
//!   [`tlmn_cmd::MemTlmnWallet`] — đã bền qua restart nhờ file JSON
//!   `data/tlmn_wallet.json` (ví Users Supabase thật vẫn là phase sau).
//!
//! Hết giờ lượt: mỗi session/room giữ `turn_deadline_ms` + token; hàm
//! `schedule_*` trả ticket, fun.rs hẹn giờ nền rồi gọi `*_timeout_*` để
//! xác thực ticket (ticket cũ / đã đánh nước khác thì bị từ chối).
//! Không unwrap() trên đường nóng; mọi lỗi trả mã `&'static str`
//! trùng mã lỗi bản JS (NO_GAME, NOT_TURN, OCCUPIED, ...).

use std::sync::{Mutex, OnceLock};

/// Lớp lệnh `/caro` — xem [`caro_cmd`]: parse lệnh/tin nhắn thường,
/// menu chọn chế độ, thống kê sao/BXH, và hợp đồng nối dây cho router.
pub mod caro_cmd;
pub mod clock;
pub mod game_stats;
pub mod ghepchu;
pub mod local_dict;
pub mod noitu_cmd;
pub mod sam_cmd;
pub mod game_token;
pub mod tlmn_cmd;
pub mod tutien_cmd;
pub mod escrow;
pub mod room_persist;
pub mod wallet_migrate;

/// Thời gian hiện tại (ms epoch). Dùng cho deadline hết giờ lượt.
/// Định dạng số theo kiểu vi-VN (dấu chấm phân cách hàng nghìn): 1.234.567.
/// JS dùng `Number.toLocaleString("vi-VN")`.
pub fn format_vi(n: i64) -> String {
    let neg = n < 0;
    let digits: Vec<char> = n.unsigned_abs().to_string().chars().collect();
    let mut out = String::new();
    for (i, c) in digits.iter().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push('.');
        }
        out.push(*c);
    }
    if neg {
        format!("-{out}")
    } else {
        out
    }
}

pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Toàn bộ state game trong bộ nhớ, chia theo game.
#[derive(Default)]
pub struct Games {
    pub caro: caro::CaroStore,
    pub noitu: noitu::NoituStore,
    pub noitu_quick: noitu::QuickStore,
    pub noitu_rooms: noitu::NoituRoomStore,
    pub sam: sam::SamStore,
    pub tlmn: tlmn::TlmnStore,
    pub ghepchu: ghepchu::GhepchuStore,
}

/// Store game toàn cục (một instance duy nhất cho cả process).
pub fn games() -> &'static Mutex<Games> {
    static GAMES: OnceLock<Mutex<Games>> = OnceLock::new();
    GAMES.get_or_init(|| Mutex::new(Games::default()))
}

/// Lấy tên hiển thị, cắt tối đa 40 ký tự như bản JS.
pub fn clean_name(name: &str, fallback: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        fallback.to_string()
    } else {
        name.chars().take(40).collect()
    }
}

/// Lá bài chung cho Sâm và Tiến Lên (bản JS: `core/games/samEngine.js`,
/// `core/games/tlmnEngine.js`; logic Rust gốc: `native/game-core-rs`
/// `sam_engine.rs` / `tlmn_engine.rs`).
pub mod cards {
    use rand::seq::SliceRandom;
    use rand::thread_rng;
    use std::fmt;

    /// Chất: b = Bích ♠, ch = Chuồn ♣, r = Rô ♦, c = Cơ ♥.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
    pub enum Suit {
        Spades,
        Clubs,
        Diamonds,
        Hearts,
    }

    impl Suit {
        /// Trọng số so chất của Sâm (chỉ so số, chất chỉ để sắp xếp).
        pub fn sam_weight(self) -> i32 {
            match self {
                Suit::Spades => 0,
                Suit::Clubs => 1,
                Suit::Diamonds => 2,
                Suit::Hearts => 3,
            }
        }
        /// Trọng số so chất của Tiến Lên: ♠ < ♣ < ♦ < ♥.
        pub fn tlmn_weight(self) -> i32 {
            self.sam_weight()
        }
        pub fn code(self) -> &'static str {
            match self {
                Suit::Spades => "b",
                Suit::Clubs => "ch",
                Suit::Diamonds => "r",
                Suit::Hearts => "c",
            }
        }
        pub fn symbol(self) -> &'static str {
            match self {
                Suit::Spades => "♠",
                Suit::Clubs => "♣",
                Suit::Diamonds => "♦",
                Suit::Hearts => "♥",
            }
        }
        pub fn name(self) -> &'static str {
            match self {
                Suit::Spades => "Bích",
                Suit::Clubs => "Chuồn",
                Suit::Diamonds => "Rô",
                Suit::Hearts => "Cơ",
            }
        }
        pub fn from_code(code: &str) -> Option<Suit> {
            match code {
                "b" => Some(Suit::Spades),
                "ch" | "t" | "dt" => Some(Suit::Clubs),
                "r" => Some(Suit::Diamonds),
                "c" => Some(Suit::Hearts),
                _ => None,
            }
        }
    }

    /// Một lá bài. `rank`: 3..=10, J=11, Q=12, K=13, A=14, 2=15.
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
    pub struct Card {
        pub rank: u8,
        pub suit: Suit,
    }

    impl Card {
        pub fn new(rank: u8, suit: Suit) -> Option<Card> {
            if (3..=15).contains(&rank) {
                Some(Card { rank, suit })
            } else {
                None
            }
        }
        /// Mã lá như bản JS: `3b`, `10ch`, `ac`... (`id` trong JS).
        pub fn id(self) -> String {
            format!("{}{}", self.rank, self.suit.code())
        }
        /// Mã gõ khi đánh bài: `3b`, `10ch`, `ac`.
        pub fn code(self) -> String {
            format!("{}{}", rank_label(self.rank).to_lowercase(), self.suit.code())
        }
        pub fn label(self) -> String {
            format!("{}{}", rank_label(self.rank), self.suit.symbol())
        }
        pub fn name(self) -> String {
            format!("{}{}", rank_label(self.rank), self.suit.name())
        }
    }

    impl fmt::Display for Card {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "{}", self.label())
        }
    }

    pub fn rank_label(rank: u8) -> String {
        match rank {
            3..=10 => rank.to_string(),
            11 => "J".to_string(),
            12 => "Q".to_string(),
            13 => "K".to_string(),
            14 => "A".to_string(),
            15 => "2".to_string(),
            _ => rank.to_string(),
        }
    }

    pub fn parse_rank_token(token: &str) -> Option<u8> {
        match token {
            "j" => Some(11),
            "q" => Some(12),
            "k" => Some(13),
            "a" => Some(14),
            "2" => Some(15),
            "10" => Some(10),
            _ => token.parse::<u8>().ok().filter(|r| (3..=9).contains(r)),
        }
    }

    /// Bộ 52 lá, thứ tự 3♠..2♥ (như `sam_create_deck` / `tlmn_create_deck`).
    pub fn create_deck() -> Vec<Card> {
        let mut deck = Vec::with_capacity(52);
        for rank in 3..=15u8 {
            for suit in [Suit::Spades, Suit::Clubs, Suit::Diamonds, Suit::Hearts] {
                deck.push(Card { rank, suit });
            }
        }
        deck
    }

    pub fn shuffle_deck(mut deck: Vec<Card>) -> Vec<Card> {
        deck.shuffle(&mut thread_rng());
        deck
    }

    /// Sắp xếp tay bài theo số rồi chất (Sâm).
    pub fn sort_hand_sam(mut cards: Vec<Card>) -> Vec<Card> {
        cards.sort_by(|a, b| {
            a.rank.cmp(&b.rank).then(a.suit.sam_weight().cmp(&b.suit.sam_weight()))
        });
        cards
    }

    /// Sắp xếp tay bài theo số rồi chất (Tiến Lên, chất ♥ cao nhất).
    pub fn sort_hand_tlmn(mut cards: Vec<Card>) -> Vec<Card> {
        cards.sort_by(|a, b| {
            a.rank.cmp(&b.rank).then(a.suit.tlmn_weight().cmp(&b.suit.tlmn_weight()))
        });
        cards
    }

    pub fn remove_cards(hand: &[Card], played: &[Card]) -> Vec<Card> {
        let mut rest = hand.to_vec();
        for card in played {
            if let Some(pos) = rest.iter().position(|c| *c == *card) {
                rest.remove(pos);
            }
        }
        rest
    }

    pub fn format_cards(cards: &[Card]) -> String {
        cards.iter().map(|c| c.label()).collect::<Vec<_>>().join(" ")
    }

    /// Bộ bài: lẻ / đôi / sám / tứ quý / sảnh / (TLMN) đôi thông.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ComboKind {
        Single,
        Pair,
        Triple,
        FourKind,
        Straight,
        PairRun,
    }

    impl ComboKind {
        pub fn label(self) -> &'static str {
            match self {
                ComboKind::Single => "Lẻ",
                ComboKind::Pair => "Đôi",
                ComboKind::Triple => "Sám cô",
                ComboKind::FourKind => "Tứ quý",
                ComboKind::Straight => "Sảnh",
                ComboKind::PairRun => "Đôi thông",
            }
        }
    }

    #[derive(Debug, Clone)]
    pub struct Combo {
        pub kind: ComboKind,
        /// Số lá trong 1 "đơn vị" so sánh: sảnh = số lá; đôi thông = số đôi.
        pub length: usize,
        pub main_rank: u8,
        pub high_suit: i32,
        pub cards: Vec<Card>,
    }

    impl Combo {
        pub fn card_count(&self) -> usize {
            self.cards.len()
        }
    }
}

/// Cờ Caro 16×16 — port từ `plugins/commands/caro.js` +
/// `native/game-core-rs/src/caro_engine.rs` + `caro_service.rs`.
/// Luật: bàn 16×16 (ô 001–256), X đi trước, 5 quân liên tiếp thắng,
/// mỗi lượt 60 giây, phòng PvP tự hủy sau 5 phút không ai vào.
/// Điểm: thắng +2⭐, thua −1⭐ (không dưới 0), hòa 0 — việc ghi điểm
/// vào Users store là việc sau (fun.rs chỉ báo kết quả).
pub mod caro {
    use crate::now_ms;
    use std::collections::HashMap;

    pub const BOARD_SIZE: usize = 16;
    pub const CELL_COUNT: usize = BOARD_SIZE * BOARD_SIZE;
    pub const WIN_LENGTH: usize = 5;
    pub const TURN_TIMEOUT_MS: u64 = 60_000;
    pub const LOBBY_TIMEOUT_MS: u64 = 5 * 60_000;

    const DIRECTIONS: [(isize, isize); 4] = [(0, 1), (1, 0), (1, 1), (1, -1)];

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Mode {
        Solo,
        Pvp,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Status {
        Waiting,
        Active,
        Ended,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PlayerKind {
        Human,
        Bot,
    }

    #[derive(Debug, Clone)]
    pub struct Player {
        pub uid: String,
        pub name: String,
        pub kind: PlayerKind,
    }

    #[derive(Debug, Clone)]
    pub struct CaroSession {
        pub thread_id: String,
        pub mode: Mode,
        pub status: Status,
        pub owner_id: String,
        pub host_symbol: char,
        /// players[0] = X, players[1] = O.
        pub players: [Option<Player>; 2],
        pub board: [Option<char>; CELL_COUNT],
        pub turn_symbol: char,
        pub moves: u32,
        pub created_at_ms: u64,
        pub turn_deadline_ms: Option<u64>,
        pub turn_token: u64,
        pub lobby_deadline_ms: Option<u64>,
        pub lobby_token: u64,
        pub generation: u64,
    }

    impl CaroSession {
        pub fn player(&self, symbol: char) -> Option<&Player> {
            match symbol {
                'X' => self.players[0].as_ref(),
                'O' => self.players[1].as_ref(),
                _ => None,
            }
        }
        pub fn turn_player(&self) -> Option<&Player> {
            self.player(self.turn_symbol)
        }
        pub fn is_player(&self, uid: &str) -> bool {
            self.players.iter().flatten().any(|p| p.kind == PlayerKind::Human && p.uid == uid)
        }
        pub fn symbol_of(&self, uid: &str) -> Option<char> {
            for (i, p) in self.players.iter().enumerate() {
                if let Some(p) = p {
                    if p.kind == PlayerKind::Human && p.uid == uid {
                        return Some(if i == 0 { 'X' } else { 'O' });
                    }
                }
            }
            None
        }
    }

    fn other(symbol: char) -> char {
        if symbol == 'X' { 'O' } else { 'X' }
    }

    fn inside(row: isize, col: isize) -> bool {
        row >= 0 && row < BOARD_SIZE as isize && col >= 0 && col < BOARD_SIZE as isize
    }

    /// 5 quân liên tiếp qua ô vừa đánh (không tràn hàng — như bản Rust gốc).
    pub fn check_winner(board: &[Option<char>; CELL_COUNT], cell_index: usize, symbol: char) -> bool {
        if cell_index >= CELL_COUNT {
            return false;
        }
        let row = (cell_index / BOARD_SIZE) as isize;
        let col = (cell_index % BOARD_SIZE) as isize;
        for (dr, dc) in DIRECTIONS {
            let mut count = 1usize;
            for dir in [-1isize, 1isize] {
                let mut r = row + dr * dir;
                let mut c = col + dc * dir;
                while inside(r, c) {
                    let idx = r as usize * BOARD_SIZE + c as usize;
                    if board[idx] != Some(symbol) {
                        break;
                    }
                    count += 1;
                    r += dr * dir;
                    c += dc * dir;
                }
            }
            if count >= WIN_LENGTH {
                return true;
            }
        }
        false
    }

    fn windows() -> Vec<[usize; WIN_LENGTH]> {
        let mut out = Vec::new();
        for (dr, dc) in DIRECTIONS {
            for row in 0..BOARD_SIZE {
                for col in 0..BOARD_SIZE {
                    let er = row as isize + dr * (WIN_LENGTH as isize - 1);
                    let ec = col as isize + dc * (WIN_LENGTH as isize - 1);
                    if !inside(er, ec) {
                        continue;
                    }
                    let mut cells = [0usize; WIN_LENGTH];
                    for o in 0..WIN_LENGTH {
                        let r = row as isize + dr * o as isize;
                        let c = col as isize + dc * o as isize;
                        cells[o] = r as usize * BOARD_SIZE + c as usize;
                    }
                    out.push(cells);
                }
            }
        }
        out
    }

    /// AI: thắng ngay nếu được, chặn 4 của đối thủ, rồi chấm điểm cửa sổ.
    pub fn choose_ai_move(board: &[Option<char>; CELL_COUNT], ai_symbol: char) -> Option<u32> {
        if ai_symbol != 'X' && ai_symbol != 'O' {
            return None;
        }
        let opp = other(ai_symbol);
        let immediate = |sym: char| {
            (0..CELL_COUNT).find(|&i| {
                board[i].is_none() && {
                    let mut b = *board;
                    b[i] = Some(sym);
                    check_winner(&b, i, sym)
                }
            })
        };
        if let Some(i) = immediate(ai_symbol) {
            return Some(i as u32 + 1);
        }
        if let Some(i) = immediate(opp) {
            return Some(i as u32 + 1);
        }
        let attack = [0.0f64, 4.0, 32.0, 300.0, 30000.0];
        let defence = [0.0f64, 6.0, 48.0, 420.0, 36000.0];
        let mut scores = [0.0f64; CELL_COUNT];
        for w in windows() {
            let mut own = 0usize;
            let mut enemy = 0usize;
            let mut empty = [0usize; WIN_LENGTH];
            let mut n_empty = 0usize;
            for &i in &w {
                match board[i] {
                    Some(v) if v == ai_symbol => own += 1,
                    Some(v) if v == opp => enemy += 1,
                    _ => {
                        empty[n_empty] = i;
                        n_empty += 1;
                    }
                }
            }
            if n_empty == 0 || (own > 0 && enemy > 0) {
                continue;
            }
            let weight = if own > 0 { attack[own] } else { defence[enemy] };
            for &i in &empty[..n_empty] {
                scores[i] += weight;
            }
        }
        let center = (BOARD_SIZE as f64 - 1.0) / 2.0;
        let mut best: Option<usize> = None;
        let mut best_score = f64::NEG_INFINITY;
        for i in 0..CELL_COUNT {
            if board[i].is_some() {
                continue;
            }
            let row = (i / BOARD_SIZE) as f64;
            let col = (i % BOARD_SIZE) as f64;
            let distance = (row - center).abs() + (col - center).abs();
            let mut neighbors = 0usize;
            for dr in -1isize..=1 {
                for dc in -1isize..=1 {
                    if dr == 0 && dc == 0 {
                        continue;
                    }
                    let r = row as isize + dr;
                    let c = col as isize + dc;
                    if !inside(r, c) {
                        continue;
                    }
                    if board[r as usize * BOARD_SIZE + c as usize].is_some() {
                        neighbors += 1;
                    }
                }
            }
            let score = scores[i] + neighbors as f64 * 1.5 - distance * 0.05;
            if score > best_score {
                best_score = score;
                best = Some(i);
            }
        }
        best.map(|i| i as u32 + 1)
    }

    /// Bàn cờ dạng text, y hệt `renderBoard` trong caro.js.
    pub fn render_board(board: &[Option<char>; CELL_COUNT]) -> String {
        let mut lines = Vec::with_capacity(BOARD_SIZE);
        for row in 0..BOARD_SIZE {
            let mut cells = Vec::with_capacity(BOARD_SIZE);
            for col in 0..BOARD_SIZE {
                let index = row * BOARD_SIZE + col;
                match board[index] {
                    Some(v) => cells.push(format!(" {v} ")),
                    None => cells.push(format!("{:03}", index + 1)),
                }
            }
            lines.push(format!("{:02} | {}", row + 1, cells.join(" ")));
        }
        lines.join("\n")
    }

    pub fn turn_line(session: &CaroSession) -> String {
        match session.status {
            Status::Waiting => "⏳ Đang chờ người chơi thứ hai tham gia phòng Caro.".to_string(),
            Status::Active => match session.turn_player() {
                Some(p) => {
                    let name = if p.kind == PlayerKind::Bot { "🤖 Bot AI".to_string() } else { p.name.clone() };
                    format!(
                        "🎯 Lượt {}: {}\n⏳ Mỗi lượt có 60 giây. Nhập số ô từ 001–256 để đánh.",
                        session.turn_symbol, name
                    )
                }
                None => String::new(),
            },
            Status::Ended => String::new(),
        }
    }

    /// Caption bàn cờ, y hệt `boardCaption` trong caro.js.
    pub fn board_caption(session: &CaroSession, heading: &str, extra_lines: &[String]) -> String {
        let mut lines = vec![
            heading.to_string(),
            format!(
                "Chế độ: {} • Nước đi: {}",
                if session.mode == Mode::Solo { "Solo đấu AI" } else { "PvP" },
                session.moves
            ),
            turn_line(session),
            "💡 Ô trống hiện số 001–256; ví dụ nhập 125.".to_string(),
        ];
        lines.extend(extra_lines.iter().cloned());
        lines.into_iter().filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")
    }

    pub fn board_message(session: &CaroSession, heading: &str) -> String {
        [board_caption(session, heading, &[]), render_board(&session.board)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[derive(Debug, Clone)]
    pub struct MoveOutcome {
        pub session: CaroSession,
        pub cell: u32,
        pub symbol: char,
        pub won: bool,
        pub draw: bool,
        pub finished: bool,
        pub winner_symbol: Option<char>,
    }

    #[derive(Debug, Clone)]
    pub struct EndOutcome {
        pub session: CaroSession,
        pub winner_symbol: char,
        pub loser_symbol: char,
        pub draw: bool,
        pub reason: &'static str, // "resign" | "leave" | "timeout"
    }

    #[derive(Debug, Clone)]
    pub struct LeaveOutcome {
        pub session: CaroSession,
        /// true khi chủ phòng rời phòng chờ / ván solo bị hủy (không tính sao).
        pub cancelled: bool,
        pub end: Option<EndOutcome>,
    }

    /// Ticket hết giờ lượt: fun.rs hẹn giờ nền rồi gọi `validate_turn_timeout`.
    #[derive(Debug, Clone, Copy)]
    pub struct TurnTicket {
        pub deadline_ms: u64,
        pub token: u64,
        pub generation: u64,
        pub moves: u32,
        pub symbol: char,
    }

    #[derive(Debug, Clone, Copy)]
    pub struct LobbyTicket {
        pub deadline_ms: u64,
        pub token: u64,
        pub generation: u64,
    }

    #[derive(Default)]
    pub struct CaroStore {
        sessions: HashMap<String, CaroSession>,
        /// Bàn cuối cùng của mỗi nhóm sau khi ván kết thúc (rời/hủy/
        /// hết giờ/thắng thua) — JS nhớ bàn theo nhóm qua `boardCards`
        /// (`plugins/commands/caro.js`); Rust trước đây xóa hẳn trong
        /// `finish()` nên người chơi quay lại nhóm sau khi rời chỉ còn
        /// thấy "Nhóm hiện không có ván Caro". `finish()` chuyển bàn
        /// vào đây thay vì vứt; `/caro board` và menu `/caro` trần
        /// hiển thị lại bàn này khi không còn ván đang chạy. Ván mới
        /// mở ra thì xóa bàn nhớ (bàn mới thay thế).
        last_boards: HashMap<String, CaroSession>,
        next_generation: u64,
    }

    impl CaroStore {
        pub fn get(&self, thread_id: &str) -> Option<CaroSession> {
            self.sessions.get(thread_id).cloned()
        }
        pub fn is_busy(&self, thread_id: &str) -> bool {
            self.sessions.get(thread_id).is_some_and(|s| s.status != Status::Ended)
        }
        pub fn is_playing(&self, thread_id: &str) -> bool {
            self.sessions.get(thread_id).is_some_and(|s| s.status == Status::Active)
        }
        /// Kết thúc ván: dời session khỏi bàn đang chơi nhưng GIỮ lại
        /// làm "bàn cũ" của nhóm (xem `last_boards`) để `/caro board`
        /// vẫn xem lại được sau khi người chơi rời/quay lại.
        pub fn finish(&mut self, thread_id: &str) -> bool {
            match self.sessions.remove(thread_id) {
                Some(session) => {
                    self.last_boards.insert(thread_id.to_string(), session);
                    true
                }
                None => false,
            }
        }

        /// Bàn cũ đã kết thúc của nhóm (nếu có) — `/caro board` dùng
        /// khi không còn ván đang chạy.
        pub fn last_board(&self, thread_id: &str) -> Option<CaroSession> {
            self.last_boards.get(thread_id).cloned()
        }

        fn generation(&mut self) -> u64 {
            self.next_generation = self.next_generation.saturating_add(1);
            self.next_generation
        }

        fn player(uid: &str, name: &str, kind: PlayerKind) -> Player {
            let fallback = if kind == PlayerKind::Bot { "Bot AI" } else { "Người chơi" };
            let name = crate::clean_name(name, fallback);
            Player { uid: uid.to_string(), name, kind }
        }

        /// Mở ván solo. `symbol`: quân người chơi muốn cầm (X/O).
        /// `human_first`: người đi trước (mặc định: X đi trước).
        pub fn start_solo(
            &mut self,
            thread_id: &str,
            uid: &str,
            name: &str,
            symbol: char,
            human_first: bool,
        ) -> Result<CaroSession, &'static str> {
            if let Some(cur) = self.sessions.get(thread_id) {
                if cur.status != Status::Ended {
                    return Err("RUNNING");
                }
            }
            let human_symbol = if symbol == 'O' { 'O' } else { 'X' };
            let bot_symbol = other(human_symbol);
            let human = Self::player(uid, name, PlayerKind::Human);
            let bot = Self::player("BOT", "Bot AI", PlayerKind::Bot);
            let players = if human_symbol == 'X' { [Some(human), Some(bot)] } else { [Some(bot), Some(human)] };
            let turn_symbol = if human_first { human_symbol } else { bot_symbol };
            let session = CaroSession {
                thread_id: thread_id.to_string(),
                mode: Mode::Solo,
                status: Status::Active,
                owner_id: uid.to_string(),
                host_symbol: human_symbol,
                players,
                board: [None; CELL_COUNT],
                turn_symbol,
                moves: 0,
                created_at_ms: now_ms(),
                turn_deadline_ms: None,
                turn_token: 0,
                lobby_deadline_ms: None,
                lobby_token: 0,
                generation: self.generation(),
            };
            self.last_boards.remove(thread_id);
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(session)
        }

        pub fn start_pvp(
            &mut self,
            thread_id: &str,
            uid: &str,
            name: &str,
            symbol: char,
        ) -> Result<CaroSession, &'static str> {
            if let Some(cur) = self.sessions.get(thread_id) {
                if cur.status != Status::Ended {
                    return Err("RUNNING");
                }
            }
            let host_symbol = if symbol == 'O' { 'O' } else { 'X' };
            let host = Self::player(uid, name, PlayerKind::Human);
            let players = if host_symbol == 'X' { [Some(host), None] } else { [None, Some(host)] };
            let session = CaroSession {
                thread_id: thread_id.to_string(),
                mode: Mode::Pvp,
                status: Status::Waiting,
                owner_id: uid.to_string(),
                host_symbol,
                players,
                board: [None; CELL_COUNT],
                turn_symbol: 'X',
                moves: 0,
                created_at_ms: now_ms(),
                turn_deadline_ms: None,
                turn_token: 0,
                lobby_deadline_ms: None,
                lobby_token: 0,
                generation: self.generation(),
            };
            self.last_boards.remove(thread_id);
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(session)
        }

        pub fn join(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<(CaroSession, Player), &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.mode != Mode::Pvp || session.status != Status::Waiting {
                return Err("NOT_WAITING");
            }
            if session.owner_id == uid {
                return Err("OWNER_CANNOT_JOIN");
            }
            let guest_symbol = other(session.host_symbol);
            let slot = if guest_symbol == 'X' { 0 } else { 1 };
            if session.players[slot].is_some() {
                return Err("FULL");
            }
            let player = Self::player(uid, name, PlayerKind::Human);
            session.players[slot] = Some(player.clone());
            session.status = Status::Active;
            session.turn_symbol = 'X';
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok((session, player))
        }

        fn apply_move(&mut self, mut session: CaroSession, cell: u32, symbol: char) -> MoveOutcome {
            let index = (cell - 1) as usize;
            session.board[index] = Some(symbol);
            session.moves += 1;
            let won = check_winner(&session.board, index, symbol);
            let draw = !won && session.board.iter().all(|c| c.is_some());
            let finished = won || draw;
            if finished {
                session.status = Status::Ended;
            } else {
                session.turn_symbol = other(symbol);
            }
            session.turn_deadline_ms = None;
            self.sessions.insert(session.thread_id.clone(), session.clone());
            MoveOutcome {
                session,
                cell,
                symbol,
                won,
                draw,
                finished,
                winner_symbol: if won { Some(symbol) } else { None },
            }
        }

        /// Người chơi đánh ô 1–256. Mã lỗi: NO_GAME / NOT_PLAYER /
        /// NOT_TURN / OUT_OF_RANGE / OCCUPIED.
        pub fn play_move(&mut self, thread_id: &str, uid: &str, cell: u32) -> Result<MoveOutcome, &'static str> {
            let session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != Status::Active {
                return Err("NO_GAME");
            }
            let symbol = session.symbol_of(uid).ok_or("NOT_PLAYER")?;
            if symbol != session.turn_symbol {
                return Err("NOT_TURN");
            }
            if !(1..=CELL_COUNT as u32).contains(&cell) {
                return Err("OUT_OF_RANGE");
            }
            if session.board[(cell - 1) as usize].is_some() {
                return Err("OCCUPIED");
            }
            Ok(self.apply_move(session, cell, symbol))
        }

        /// Bot đánh khi tới lượt bot (solo). Mã lỗi: NO_BOT_TURN / BOARD_FULL.
        pub fn bot_move(&mut self, thread_id: &str) -> Result<MoveOutcome, &'static str> {
            let session = self.sessions.get(thread_id).cloned().ok_or("NO_BOT_TURN")?;
            if session.status != Status::Active || session.mode != Mode::Solo {
                return Err("NO_BOT_TURN");
            }
            let symbol = session.turn_symbol;
            if session.player(symbol).is_none_or(|p| p.kind != PlayerKind::Bot) {
                return Err("NO_BOT_TURN");
            }
            let cell = choose_ai_move(&session.board, symbol).ok_or("BOARD_FULL")?;
            Ok(self.apply_move(session, cell, symbol))
        }

        /// Đầu hàng: đối thủ thắng. Mã lỗi: NO_GAME / NOT_PLAYER.
        pub fn resign(&mut self, thread_id: &str, uid: &str) -> Result<EndOutcome, &'static str> {
            self.resign_reason(thread_id, uid, "resign")
        }

        pub fn resign_reason(&mut self, thread_id: &str, uid: &str, reason: &'static str) -> Result<EndOutcome, &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != Status::Active {
                return Err("NO_GAME");
            }
            let symbol = session.symbol_of(uid).ok_or("NOT_PLAYER")?;
            let winner_symbol = other(symbol);
            session.status = Status::Ended;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(EndOutcome { session, winner_symbol, loser_symbol: symbol, draw: false, reason })
        }

        /// Rời phòng: phòng chờ/solo thì hủy ván; ván đang chơi thì tính thua.
        pub fn leave(&mut self, thread_id: &str, uid: &str) -> Result<LeaveOutcome, &'static str> {
            let session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status == Status::Waiting || session.mode == Mode::Solo {
                if session.owner_id != uid {
                    return Err("NOT_PLAYER");
                }
                let mut ended = session;
                ended.status = Status::Ended;
                self.sessions.insert(thread_id.to_string(), ended.clone());
                return Ok(LeaveOutcome { session: ended, cancelled: true, end: None });
            }
            let end = self.resign_reason(thread_id, uid, "leave")?;
            let session = end.session.clone();
            Ok(LeaveOutcome { session, cancelled: false, end: Some(end) })
        }

        /// Hủy ván (chủ phòng/Admin). Trả session đã kết thúc, hoặc None.
        pub fn stop(&mut self, thread_id: &str) -> Option<CaroSession> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            session.status = Status::Ended;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some(session)
        }

        /// Hẹn giờ lượt 60s, trả ticket để router xác thực khi hết giờ.
        pub fn schedule_turn_timeout(&mut self, thread_id: &str) -> Option<TurnTicket> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.status != Status::Active {
                return None;
            }
            if session.turn_player().is_none_or(|p| p.kind != PlayerKind::Human) {
                return None;
            }
            session.turn_token += 1;
            let deadline = now_ms().saturating_add(TURN_TIMEOUT_MS);
            session.turn_deadline_ms = Some(deadline);
            let ticket = TurnTicket {
                deadline_ms: deadline,
                token: session.turn_token,
                generation: session.generation,
                moves: session.moves,
                symbol: session.turn_symbol,
            };
            self.sessions.insert(thread_id.to_string(), session);
            Some(ticket)
        }

        /// Xác thực ticket hết giờ lượt: sai deadline/token/generation/
        /// lượt đi thì trả None (timer cũ, bỏ qua).
        pub fn validate_turn_timeout(&self, thread_id: &str, ticket: TurnTicket, now: u64) -> Option<CaroSession> {
            let session = self.sessions.get(thread_id)?;
            if session.status != Status::Active {
                return None;
            }
            if session.generation != ticket.generation
                || session.moves != ticket.moves
                || session.turn_symbol != ticket.symbol
                || session.turn_deadline_ms != Some(ticket.deadline_ms)
                || session.turn_token != ticket.token
                || now < ticket.deadline_ms
            {
                return None;
            }
            if session.turn_player().is_none_or(|p| p.kind != PlayerKind::Human) {
                return None;
            }
            Some(session.clone())
        }

        /// Hẹn hủy phòng PvP sau 5 phút chờ.
        pub fn schedule_lobby_timeout(&mut self, thread_id: &str) -> Option<LobbyTicket> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.status != Status::Waiting {
                return None;
            }
            session.lobby_token += 1;
            let deadline = now_ms().saturating_add(LOBBY_TIMEOUT_MS);
            session.lobby_deadline_ms = Some(deadline);
            let ticket = LobbyTicket { deadline_ms: deadline, token: session.lobby_token, generation: session.generation };
            self.sessions.insert(thread_id.to_string(), session);
            Some(ticket)
        }

        pub fn expire_lobby(&mut self, thread_id: &str, ticket: LobbyTicket, now: u64) -> Option<CaroSession> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.status != Status::Waiting {
                return None;
            }
            if session.generation != ticket.generation
                || session.lobby_deadline_ms != Some(ticket.deadline_ms)
                || session.lobby_token != ticket.token
                || now < ticket.deadline_ms
            {
                return None;
            }
            session.status = Status::Ended;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some(session)
        }
    }
}

/// Nối Từ — port từ `plugins/commands/noitu.js` +
/// `native/game-core-rs/src/noitu_engine.rs`, `noitu_service.rs`,
/// `noitu_room.rs`, `noitu_quick_service.rs`, `noitu_ai.rs`.
///
/// Luật chung: cụm 2–4 tiếng, tiếng sau phải bắt đầu bằng tiếng cuối
/// của cụm trước, không dùng lại cụm đã dùng. Mỗi nước đúng +1 điểm.
/// - Classic: nhiều người nối theo lượt trong nhóm.
/// - Solo (`go`): đấu Bot, mỗi lượt 60 giây, sai 3 lần thì thua;
///   thắng Bot (Bot không nối được) +5⭐. Bot trả lời từ kho cụm có
///   sẵn trong code (xem [`SOLO_BOT_PHRASES`]); khi bot bí thì tra
///   từ điển local (`local_dict::find` qua adapter `commands::dict`).
/// - Tốc độ (`q`): 1 người, 60 giây, đúng +1 điểm +1 giây, sai −5 giây.
/// - Phòng PvP (`room`): mã 4 ký tự, tối đa 8 người, chủ phòng start.
/// Ghép Chữ (`gc`) là game riêng, KHÔNG nằm trong task này.
/// BXH / reset điểm / `check` / `words` cần Users store + API từ điển:
/// CHƯA port (ghi trong báo cáo fun.rs).
pub mod noitu {
    use crate::now_ms;
    use std::collections::{HashMap, HashSet};

    pub const SOLO_TURN_MS: u64 = 60_000;
    pub const SOLO_MAX_WRONG: u32 = 3;
    pub const QUICK_DURATION_MS: u64 = 60_000;
    pub const QUICK_CORRECT_BONUS_MS: u64 = 1_000;
    pub const QUICK_WRONG_PENALTY_MS: u64 = 5_000;
    pub const ROOM_MAX_PLAYERS: usize = 8;

    const START_PHRASES: [&str; 15] = [
        "học sinh", "bông hoa", "bầu trời", "máy tính", "mặt trời",
        "đường phố", "trường học", "sách vở", "bóng đá", "điện thoại",
        "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học",
    ];

    /// Kho cụm Bot solo dùng để nối từ (2 tiếng, có nghĩa, không dấu
    /// khi so khớp). Bản JS tra từ điển online; ở đây dùng kho có sẵn
    /// để ván solo chơi được offline. Bot thua khi không còn cụm nào
    /// bắt đầu bằng tiếng cần nối và chưa dùng.
    pub const SOLO_BOT_PHRASES: &[&str] = &[
        "sinh viên", "sinh hoạt", "sinh tồn", "viên chức", "viên gạch",
        "chức vụ", "vụ án", "án mạng", "mạng lưới", "lưới điện",
        "điện thoại", "điện ảnh", "ảnh hưởng", "hưởng thụ", "thụ động",
        "động vật", "vật chất", "chất lượng", "lượng mưa", "mưa rào",
        "rào chắn", "chắn sóng", "sóng biển", "biển cả", "cả ngày",
        "ngày mai", "mai sau", "sau này", "này nọ", "nọ kia",
        "hoa hồng", "hoa quả", "quả táo", "táo bạo", "bạo lực",
        "lực lượng", "lượng tử", "tử tế", "tế nhị", "nhị phân",
        "phân tích", "tích cực", "cực nhanh", "nhanh nhẹn", "nhẹn nhàng",
        "học sinh", "học tập", "tập thể", "thể thao", "thao trường",
        "trường học", "trường hợp", "hợp đồng", "đồng hồ", "hồ nước",
        "nước biển", "nước mắt", "mắt kính", "kính trọng", "trọng tài",
        "tài năng", "năng lượng", "lượng giác", "giác quan", "quan tâm",
        "tâm hồn", "hồn nhiên", "nhiên liệu", "liệu pháp", "pháp luật",
        "luật sư", "sư phạm", "phạm vi", "vi tính", "tính toán",
        "toán học", "học bổng", "bổng lộc", "lộc phát", "phát triển",
        "triển vọng", "vọng cổ", "cổ tích", "tích trữ", "trữ lượng",
        "máy tính", "máy bay", "bay bổng", "bổng dưng", "dưng dưng",
        "bàn học", "bàn ghế", "ghế đá", "đá bóng", "bóng đá",
        "bóng bàn", "bàn tay", "tay chân", "chân thành", "thành công",
        "công việc", "việc làm", "làm việc", "việc nhà", "nhà cửa",
        "cửa hàng", "hàng hóa", "hóa học", "hóa đơn", "đơn giản",
        "giản dị", "dịu dàng", "dàng dặc", "đặc biệt", "biệt thự",
        "thự hiện", "hiện tại", "tại sao", "sao chép", "chép bài",
        "bài học", "bài hát", "hát hay", "hay ho", "ho hen",
        "cây xanh", "cây cối", "cối xay", "xay lúa", "lúa gạo",
        "gạo nếp", "nếp sống", "sống động", "động cơ", "cơ hội",
        "hội họp", "họp mặt", "mặt trời", "trời đất", "đất nước",
        "đường phố", "đường dài", "dài lâu", "lâu đài", "đài phát",
        "sách vở", "sách báo", "báo chí", "chí khí", "khí hậu",
        "hậu quả", "quả cảm", "cảm ơn", "ơn nghĩa", "nghĩa tình",
        "tình yêu", "yêu thương", "thương hiệu", "hiệu quả",
        "cá voi", "cá chép", "chép miệng", "miệng lưỡi", "lưỡi dao",
        "trời đất", "trời mây", "trời nắng", "trời mưa", "mưa nắng",
        "tinh thần", "tinh tế", "tinh hoa", "tinh tú", "tinh anh",
        "phố phường", "phố xá", "phố cổ", "phố đông", "đông vui",
        "vở bài", "vở kịch", "kịch bản", "bản đồ", "đồ chơi",
        "biển cả", "biển xanh", "xanh lá", "lá cây", "cây cối",
        "voi rừng", "rừng xanh", "rừng núi", "núi cao", "cao sang",
        "rào cản", "cản trở", "trở ngại", "ngại ngùng", "ngùng ngụm",
    ];

    /// Bỏ dấu tiếng Việt (ký tự precomposed NFC — dạng Zalo thường gửi)
    /// và dấu tổ hợp U+0300–U+036F; đ/Đ → d.
    pub fn strip_diacritics(input: &str) -> String {
        let mut out = String::with_capacity(input.len());
        for c in input.chars() {
            if ('\u{0300}'..='\u{036f}').contains(&c) {
                continue;
            }
            let base = match c {
                'à' | 'á' | 'â' | 'ã' | 'ả' | 'ạ' | 'ă' | 'ắ' | 'ằ' | 'ẳ' | 'ẵ' | 'ặ' | 'ấ' | 'ầ' | 'ẩ' | 'ẫ' | 'ậ'
                | 'À' | 'Á' | 'Â' | 'Ã' | 'Ả' | 'Ạ' | 'Ă' | 'Ắ' | 'Ằ' | 'Ẳ' | 'Ẵ' | 'Ặ' | 'Ấ' | 'Ầ' | 'Ẩ' | 'Ẫ' | 'Ậ' => 'a',
                'è' | 'é' | 'ê' | 'ẻ' | 'ẹ' | 'ẽ' | 'ế' | 'ề' | 'ể' | 'ễ' | 'ệ'
                | 'È' | 'É' | 'Ê' | 'Ẻ' | 'Ẹ' | 'Ẽ' | 'Ế' | 'Ề' | 'Ể' | 'Ễ' | 'Ệ' => 'e',
                'ì' | 'í' | 'î' | 'ĩ' | 'ỉ' | 'ị' | 'Ì' | 'Í' | 'Î' | 'Ĩ' | 'Ỉ' | 'Ị' => 'i',
                'ò' | 'ó' | 'ô' | 'õ' | 'ỏ' | 'ọ' | 'ơ' | 'ớ' | 'ờ' | 'ở' | 'ỡ' | 'ợ' | 'ố' | 'ồ' | 'ổ' | 'ỗ' | 'ộ'
                | 'Ò' | 'Ó' | 'Ô' | 'Õ' | 'Ỏ' | 'Ọ' | 'Ơ' | 'Ớ' | 'Ờ' | 'Ở' | 'Ỡ' | 'Ợ' | 'Ố' | 'Ồ' | 'Ổ' | 'Ỗ' | 'Ộ' => 'o',
                'ù' | 'ú' | 'û' | 'ũ' | 'ủ' | 'ụ' | 'ư' | 'ứ' | 'ừ' | 'ử' | 'ữ' | 'ự'
                | 'Ù' | 'Ú' | 'Û' | 'Ũ' | 'Ủ' | 'Ụ' | 'Ư' | 'Ứ' | 'Ừ' | 'Ử' | 'Ữ' | 'Ự' => 'u',
                'ỳ' | 'ý' | 'ỵ' | 'ỷ' | 'ỹ' | 'Ỳ' | 'Ý' | 'Ỵ' | 'Ỷ' | 'Ỹ' => 'y',
                'đ' | 'Đ' => 'd',
                other => other,
            };
            out.push(base);
        }
        out
    }

    pub fn normalize_syllable(value: &str) -> String {
        strip_diacritics(&value.trim().to_lowercase())
    }

    fn clean_display(value: &str) -> String {
        let lowered = value.to_lowercase();
        let mut cleaned = String::with_capacity(lowered.len());
        for c in lowered.chars() {
            if c.is_alphabetic() || c.is_whitespace() {
                cleaned.push(c);
            } else {
                cleaned.push(' ');
            }
        }
        cleaned.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    pub fn normalize_phrase(value: &str) -> String {
        clean_display(value)
            .split(' ')
            .filter(|w| !w.is_empty())
            .map(normalize_syllable)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// Một cụm từ đã parse: 2–4 tiếng, chỉ chữ cái.
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Phrase {
        pub display: String,
        pub normalized: String,
        pub first: String,
        pub last: String,
        pub syllables: Vec<String>,
    }

    pub fn parse_phrase(value: &str) -> Option<Phrase> {
        let display = clean_display(value);
        if display.is_empty() {
            return None;
        }
        let words: Vec<&str> = display.split(' ').filter(|w| !w.is_empty()).collect();
        if !(2..=4).contains(&words.len()) {
            return None;
        }
        let syllables: Vec<String> = words.iter().map(|w| normalize_syllable(w)).collect();
        if syllables.iter().any(|w| w.is_empty() || !w.chars().all(|c| c.is_ascii_lowercase())) {
            return None;
        }
        Some(Phrase {
            display,
            normalized: syllables.join(" "),
            first: syllables.first()?.clone(),
            last: syllables.last()?.clone(),
            syllables,
        })
    }

    fn random_start_phrase() -> Phrase {
        use rand::Rng;
        let idx = rand::thread_rng().gen_range(0..START_PHRASES.len());
        parse_phrase(START_PHRASES[idx]).expect("starter phrase hợp lệ")
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NoituMode {
        Classic,
        SoloBot,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum NoituStatus {
        Active,
        Ended,
    }

    #[derive(Debug, Clone)]
    pub struct NoituPlayer {
        pub uid: String,
        pub name: String,
        pub points: u32,
    }

    #[derive(Debug, Clone)]
    pub struct NoituSession {
        pub thread_id: String,
        pub owner_id: String,
        pub owner_name: String,
        pub mode: NoituMode,
        pub status: NoituStatus,
        pub players: Vec<NoituPlayer>,
        pub turn_uid: String,
        pub current: Phrase,
        pub used: HashSet<String>,
        pub history: Vec<String>,
        pub moves: u32,
        pub started_at_ms: u64,
        pub last_move_at_ms: u64,
        // Solo:
        pub human_uid: String,
        pub bot_uid: String,
        pub wrong_attempts: u32,
        pub score: u32,
        pub turn_deadline_ms: Option<u64>,
        pub turn_token: u64,
    }

    impl NoituSession {
        pub fn current_player(&self) -> Option<&NoituPlayer> {
            self.players.iter().find(|p| p.uid == self.turn_uid)
        }
        pub fn is_player(&self, uid: &str) -> bool {
            self.players.iter().any(|p| p.uid == uid)
        }
    }

    #[derive(Debug, Clone)]
    pub struct PlayResult {
        pub session: NoituSession,
        pub phrase: Phrase,
        pub points: u32,
        pub next_player: Option<NoituPlayer>,
    }

    #[derive(Debug, Clone)]
    pub struct LeaveResult {
        pub session: NoituSession,
        pub player: NoituPlayer,
        pub empty: bool,
        pub next_player: Option<NoituPlayer>,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SoloOutcome {
        Timeout,
        Loss,    // sai 3 lần
        Forfeit, // chịu thua / stop
        AiWin,   // người thắng Bot (+5⭐)
        AiError, // Bot lỗi
        Stopped,
    }

    #[derive(Debug, Clone)]
    pub struct SoloFinish {
        pub session: NoituSession,
        pub outcome: SoloOutcome,
        /// Điểm ván solo (số nước đúng; thắng Bot thì +5 ở bước ghi điểm).
        pub score: u32,
    }

    #[derive(Default)]
    pub struct NoituStore {
        sessions: HashMap<String, NoituSession>,
    }

    impl NoituStore {
        pub fn get(&self, thread_id: &str) -> Option<NoituSession> {
            self.sessions.get(thread_id).cloned()
        }
        pub fn is_active(&self, thread_id: &str) -> bool {
            self.sessions.get(thread_id).is_some_and(|s| s.status == NoituStatus::Active)
        }
        pub fn remove(&mut self, thread_id: &str) -> bool {
            self.sessions.remove(thread_id).is_some()
        }

        /// Mở ván classic. Mã lỗi: RUNNING (nhóm đang có ván).
        pub fn start(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<NoituSession, &'static str> {
            if self.is_active(thread_id) {
                return Err("RUNNING");
            }
            let now = now_ms();
            let session = NoituSession {
                thread_id: thread_id.to_string(),
                owner_id: uid.to_string(),
                owner_name: crate::clean_name(name, "Người chơi"),
                mode: NoituMode::Classic,
                status: NoituStatus::Active,
                players: vec![NoituPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), points: 0 }],
                turn_uid: uid.to_string(),
                current: random_start_phrase(),
                used: HashSet::new(),
                history: Vec::new(),
                moves: 0,
                started_at_ms: now,
                last_move_at_ms: now,
                human_uid: String::new(),
                bot_uid: String::new(),
                wrong_attempts: 0,
                score: 0,
                turn_deadline_ms: None,
                turn_token: 0,
            };
            let mut s = session.clone();
            s.used.insert(s.current.normalized.clone());
            s.history.push(s.current.display.clone());
            self.sessions.insert(thread_id.to_string(), s.clone());
            Ok(s)
        }

        /// Mở ván solo đấu Bot. Mã lỗi: RUNNING.
        pub fn create_solo(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<NoituSession, &'static str> {
            if self.is_active(thread_id) {
                return Err("RUNNING");
            }
            let now = now_ms();
            let start = random_start_phrase();
            let session = NoituSession {
                thread_id: thread_id.to_string(),
                owner_id: uid.to_string(),
                owner_name: crate::clean_name(name, "Người chơi"),
                mode: NoituMode::SoloBot,
                status: NoituStatus::Active,
                players: vec![
                    NoituPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), points: 0 },
                    NoituPlayer { uid: "BOT".to_string(), name: "JOHNTRAN AI".to_string(), points: 0 },
                ],
                turn_uid: uid.to_string(),
                current: start.clone(),
                used: HashSet::from([start.normalized.clone()]),
                history: vec![start.display.clone()],
                moves: 0,
                started_at_ms: now,
                last_move_at_ms: now,
                human_uid: uid.to_string(),
                bot_uid: "BOT".to_string(),
                wrong_attempts: 0,
                score: 0,
                turn_deadline_ms: None,
                turn_token: 0,
            };
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(session)
        }

        pub fn join(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<(NoituSession, NoituPlayer), &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != NoituStatus::Active {
                return Err("NO_GAME");
            }
            if session.mode == NoituMode::SoloBot {
                return Err("SOLO_GAME");
            }
            if session.is_player(uid) {
                return Err("ALREADY_JOINED");
            }
            let player = NoituPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), points: 0 };
            session.players.push(player.clone());
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok((session, player))
        }

        pub fn leave(&mut self, thread_id: &str, uid: &str) -> Result<LeaveResult, &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != NoituStatus::Active {
                return Err("NO_GAME");
            }
            let idx = session.players.iter().position(|p| p.uid == uid).ok_or("NOT_JOINED")?;
            let removed = session.players.remove(idx);
            let next_player = if session.turn_uid == uid {
                let next = session.players.first().cloned();
                session.turn_uid = next.as_ref().map(|p| p.uid.clone()).unwrap_or_default();
                next
            } else {
                session.current_player().cloned()
            };
            if session.owner_id == uid {
                if let Some(next_owner) = session.players.first() {
                    session.owner_id = next_owner.uid.clone();
                    session.owner_name = next_owner.name.clone();
                }
            }
            let empty = session.players.is_empty();
            if empty {
                session.status = NoituStatus::Ended;
            }
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(LeaveResult { session, player: removed, empty, next_player })
        }

        /// Đánh một cụm. Mã lỗi: NO_GAME / NOT_JOINED / NOT_TURN /
        /// INVALID_PHRASE / WRONG_LINK / DUPLICATE.
        pub fn play(&mut self, thread_id: &str, uid: &str, text: &str) -> Result<PlayResult, &'static str> {
            self.play_inner(thread_id, uid, text, true)
        }

        fn play_inner(&mut self, thread_id: &str, uid: &str, text: &str, _award: bool) -> Result<PlayResult, &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != NoituStatus::Active {
                return Err("NO_GAME");
            }
            let idx = session.players.iter().position(|p| p.uid == uid).ok_or("NOT_JOINED")?;
            if session.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let phrase = parse_phrase(text).ok_or("INVALID_PHRASE")?;
            if phrase.first != session.current.last {
                return Err("WRONG_LINK");
            }
            if session.used.contains(&phrase.normalized) {
                return Err("DUPLICATE");
            }
            session.players[idx].points += 1;
            let points = session.players[idx].points;
            if session.mode == NoituMode::SoloBot && uid == session.human_uid {
                session.score += 1;
            }
            session.current = phrase.clone();
            session.used.insert(phrase.normalized.clone());
            session.history.push(phrase.display.clone());
            if session.history.len() > 100 {
                session.history.remove(0);
            }
            session.moves += 1;
            session.last_move_at_ms = now_ms();
            session.turn_deadline_ms = None;
            let next_idx = (idx + 1) % session.players.len();
            session.turn_uid = session.players[next_idx].uid.clone();
            let next_player = session.players.get(next_idx).cloned();
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(PlayResult { session, phrase, points, next_player })
        }

        /// Bỏ lượt: chuyển lượt cho người kế tiếp.
        pub fn pass(&mut self, thread_id: &str, uid: &str) -> Result<PlayResult, &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != NoituStatus::Active {
                return Err("NO_GAME");
            }
            let idx = session.players.iter().position(|p| p.uid == uid).ok_or("NOT_JOINED")?;
            if session.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let next_idx = (idx + 1) % session.players.len();
            session.turn_uid = session.players[next_idx].uid.clone();
            session.turn_deadline_ms = None;
            let next_player = session.players.get(next_idx).cloned();
            let phrase = session.current.clone();
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(PlayResult { session, phrase, points: 0, next_player })
        }

        /// Dừng ván classic (chủ ván/Admin gọi). Trả session đã kết thúc.
        pub fn stop(&mut self, thread_id: &str) -> Option<NoituSession> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            session.status = NoituStatus::Ended;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some(session)
        }

        // ── Solo: lượt 60 giây ──────────────────────────────
        /// Bắt đầu lượt solo: đặt deadline 60s, trả (deadline, token).
        pub fn begin_solo_turn(&mut self, thread_id: &str, now: u64) -> Option<(u64, u64)> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.mode != NoituMode::SoloBot || session.status != NoituStatus::Active {
                return None;
            }
            session.turn_token += 1;
            let deadline = now.saturating_add(SOLO_TURN_MS);
            session.turn_deadline_ms = Some(deadline);
            let token = session.turn_token;
            self.sessions.insert(thread_id.to_string(), session);
            Some((deadline, token))
        }

        pub fn solo_turn_expired(&self, thread_id: &str, now: u64) -> bool {
            self.sessions.get(thread_id).is_some_and(|s| {
                s.mode == NoituMode::SoloBot
                    && s.status == NoituStatus::Active
                    && s.turn_uid == s.human_uid
                    && s.turn_deadline_ms.is_some_and(|d| now >= d)
            })
        }

        /// Ghi 1 lần sai solo; đủ 3 lần thì thua (lost = true).
        pub fn register_solo_mistake(&mut self, thread_id: &str) -> Option<(u32, bool)> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.mode != NoituMode::SoloBot || session.status != NoituStatus::Active {
                return None;
            }
            session.wrong_attempts += 1;
            let lost = session.wrong_attempts >= SOLO_MAX_WRONG;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some((session.wrong_attempts, lost))
        }

        pub fn finish_solo(&mut self, thread_id: &str, outcome: SoloOutcome) -> Option<SoloFinish> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.mode != NoituMode::SoloBot || session.status != NoituStatus::Active {
                return None;
            }
            session.status = NoituStatus::Ended;
            session.turn_deadline_ms = None;
            let score = session.score;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some(SoloFinish { session, outcome, score })
        }

const CURATED_MEANINGS: &[(&str, &str)] = &[
    ("từ chức", "Rời bỏ chức vụ hoặc vị trí công tác mà mình đang đảm nhiệm."),
    ("học sinh", "Người học tập tại trường phổ thông."),
    ("bông hoa", "Bộ phận của cây, thường có màu sắc và hương thơm, dùng để sinh sản."),
    ("bầu trời", "Khoảng không gian rộng lớn nhìn thấy phía trên mặt đất."),
    ("trường học", "Nơi tổ chức việc dạy và học."),
    ("bóng đá", "Môn thể thao mà hai đội dùng chân đưa bóng vào khung thành đối phương."),
    ("nước biển", "Nước mặn tạo thành biển và đại dương."),
    ("cây xanh", "Cây cối có lá chứa diệp lục và thường có màu xanh."),
    ("cá voi", "Động vật có vú sống ở biển, có thân hình lớn."),
    ("mưa rào", "Cơn mưa thường đến nhanh, hạt mưa lớn và kéo dài không lâu."),
    ("bàn học", "Chiếc bàn dùng để ngồi học hoặc làm việc."),
    ("sinh viên", "Người đang theo học tại trường cao đẳng hoặc đại học."),
    ("sinh nhật", "Ngày kỷ niệm ngày một người được sinh ra."),
    ("sinh học", "Ngành khoa học nghiên cứu về sự sống và sinh vật."),
    ("sinh giới", "Toàn bộ thế giới sinh vật, bao gồm các sinh vật sống trên Trái Đất."),
    ("hoa hồng", "Loài hoa có cánh mềm, thường có gai ở thân và nhiều màu sắc."),
    ("hoa quả", "Cách gọi chung các loại quả dùng làm thực phẩm."),
    ("hoa lá", "Cây cỏ, hoa và lá nói chung."),
    ("trời xanh", "Bầu trời có màu xanh khi thời tiết quang đãng."),
    ("trời mưa", "Hiện tượng nước từ khí quyển rơi xuống mặt đất."),
    ("trời nắng", "Thời tiết có ánh sáng và nhiệt từ Mặt Trời chiếu xuống."),
    ("học tập", "Quá trình tiếp thu kiến thức và rèn luyện kỹ năng."),
    ("học hành", "Việc học tập, trau dồi kiến thức."),
    ("học phí", "Khoản tiền phải nộp cho cơ sở giáo dục để được học."),
    ("đá bóng", "Hoạt động chơi bóng đá."),
    ("đá cầu", "Môn thể thao dùng chân tâng và chuyền quả cầu."),
    ("đá quý", "Khoáng vật hiếm có vẻ đẹp, thường dùng làm trang sức."),
    ("biển cả", "Vùng biển rộng lớn."),
    ("biển xanh", "Biển có màu xanh do ánh sáng và đặc điểm của nước biển."),
    ("biển đảo", "Các vùng biển và đảo thuộc một khu vực."),
    ("xanh mát", "Có màu xanh và tạo cảm giác dịu, dễ chịu."),
    ("xanh tươi", "Có màu xanh non, tràn đầy sức sống."),
    ("xanh biếc", "Có màu xanh đậm và trong."),
    ("voi rừng", "Voi sống trong môi trường tự nhiên."),
    ("voi con", "Voi còn nhỏ."),
    ("voi châu á", "Loài voi sinh sống chủ yếu ở Nam Á và Đông Nam Á."),
    ("rào chắn", "Vật hoặc kết cấu dùng để ngăn cách, bảo vệ."),
    ("rào cản", "Điều gây trở ngại cho một hoạt động hoặc quá trình."),
    ("rào giậu", "Hàng rào làm bằng cây, tre hoặc vật liệu khác để bao quanh."),
    ("viên chức", "Công dân được tuyển dụng vào vị trí việc làm tại đơn vị sự nghiệp công lập."),
    ("viên mãn", "Đầy đủ, trọn vẹn và đạt trạng thái như mong muốn."),
    ("viên ngọc", "Viên đá quý có giá trị, thường được chế tác làm trang sức."),
    ("chức năng", "Vai trò hoặc công dụng của một người, vật hay bộ phận."),
    ("chức vụ", "Vị trí hoặc vai trò được giao trong một tổ chức."),
    ("chức trách", "Nhiệm vụ và trách nhiệm gắn với một vị trí."),
    ("năng lượng", "Đại lượng vật lý đặc trưng cho khả năng sinh công."),
    ("năng suất", "Lượng sản phẩm hoặc kết quả tạo ra trong một đơn vị thời gian."),
    ("năng động", "Chủ động, linh hoạt và tích cực trong hoạt động."),
    ("lượng tử", "Một đơn vị rời rạc của đại lượng vật lý trong lý thuyết lượng tử."),
    ("lượng giác", "Nhánh toán học nghiên cứu quan hệ giữa góc và cạnh của tam giác."),
    ("tử tế", "Có cách cư xử tốt, biết quan tâm và tôn trọng người khác."),
    ("tử vi", "Hình thức luận đoán vận mệnh dựa trên ngày giờ sinh theo quan niệm dân gian."),
    ("tử số", "Số nằm ở phía trên của vạch phân số."),
    ("tế nhị", "Khéo léo, ý tứ trong cách cư xử."),
    ("tế bào", "Đơn vị cấu trúc và chức năng cơ bản của cơ thể sống."),
    ("nhịp điệu", "Sự lặp lại có quy luật của âm thanh hoặc chuyển động."),
    ("nhị phân", "Hệ đếm cơ số hai, chỉ sử dụng hai chữ số 0 và 1."),
    ("điệu nhạc", "Giai điệu hoặc nét nhạc có đặc điểm riêng."),
    ("điệu bộ", "Cử chỉ và dáng vẻ thể hiện qua hành động."),
    ("điệu nhảy", "Chuỗi động tác cơ thể theo nhạc."),
    ("nhạc cụ", "Dụng cụ dùng để tạo ra âm thanh trong âm nhạc."),
    ("nhạc sĩ", "Người sáng tác hoặc hoạt động chuyên môn về âm nhạc."),
    ("cụ thể", "Rõ ràng, xác định, không chung chung."),
    ("cụ già", "Người đã cao tuổi."),
    ("thể thao", "Hoạt động vận động có quy tắc nhằm rèn luyện sức khỏe hoặc thi đấu."),
    ("thể chất", "Những đặc điểm và năng lực về cơ thể của con người."),
    ("thao trường", "Nơi tổ chức luyện tập quân sự."),
    ("thao tác", "Động tác hoặc cách thực hiện một công việc."),
    ("trường đời", "Môi trường xã hội nơi con người trải nghiệm và học hỏi."),
    ("tập trung", "Dồn sự chú ý hoặc nguồn lực vào một việc."),
    ("tập luyện", "Thực hành lặp lại để nâng cao kỹ năng hoặc thể lực."),
    ("trung tâm", "Phần hoặc điểm ở giữa; nơi tập trung hoạt động."),
    ("trung thực", "Ngay thẳng, tôn trọng sự thật."),
    ("tâm lý", "Những hiện tượng và quá trình diễn ra trong đời sống tinh thần."),
    ("tâm hồn", "Đời sống tình cảm và tinh thần của con người."),
    ("lý tưởng", "Mục tiêu cao đẹp mà con người hướng tới."),
    ("lý do", "Điều giải thích nguyên nhân của một sự việc."),
    ("tưởng tượng", "Tạo ra hình ảnh hoặc ý tưởng trong trí óc."),
    ("tượng trưng", "Dùng hình ảnh hoặc sự vật để đại diện cho ý nghĩa khác."),
    ("thực tế", "Những gì tồn tại hoặc diễn ra trong đời sống thực."),
    ("thực hành", "Áp dụng kiến thức vào hoạt động hoặc công việc cụ thể."),
    ("hành động", "Việc làm có chủ ý của con người."),
    ("hành trình", "Quá trình di chuyển hoặc trải qua một chặng đường."),
    // 5 cụm mở màn của bản Rust không có trong map native (START_PHRASES
    // rộng hơn OPENING_PHRASES của JS) — viết thêm cùng giọng để mọi cụm
    // mở màn đều có nghĩa, ván solo không bao giờ thiếu nghĩa mở màn.
    ("máy tính", "Thiết bị điện tử dùng để xử lý thông tin và dữ liệu."),
    ("mặt trời", "Ngôi sao ở trung tâm hệ Mặt Trời, chiếu sáng và sưởi ấm Trái Đất."),
    ("đường phố", "Con đường trong khu dân cư hoặc đô thị."),
    ("sách vở", "Sách và vở dùng cho việc học tập."),
    ("điện thoại", "Thiết bị dùng để liên lạc bằng giọng nói và tin nhắn."),
];

    /// Nghĩa curated cho 1 cụm — port `curated_definition` của
    /// `native/game-core-rs/src/noitu_ai.rs` (JS `getCuratedMeaning`:
    /// tra map này TRƯỚC khi gọi API từ điển). So khớp sau khi chuẩn
    /// hóa (bỏ dấu) nên "HỌC SINH!" vẫn trúng.
    pub fn curated_meaning(phrase: &str) -> Option<&'static str> {
        let normalized = normalize_phrase(phrase);
        if normalized.is_empty() {
            return None;
        }
        Self::CURATED_MEANINGS
            .iter()
            .find(|(key, _)| normalize_phrase(key) == normalized)
            .map(|(_, definition)| *definition)
    }

    /// Bot chọn cụm nối tiếp tiếng cuối hiện tại, chưa dùng, và PHẢI có
    /// nghĩa curated — port `choose_reply_with_meaning` của native
    /// (JS `chooseReplyWithMeaning`: không có cụm kèm nghĩa thì Bot bí,
    /// người chơi thắng +5⭐). Khác `bot_reply` (chỉ cần nối được):
    /// hàm này đảm bảo lượt Bot luôn in được dòng "📖 Ý nghĩa".
    pub fn bot_reply_with_meaning(session: &NoituSession) -> Option<(Phrase, &'static str)> {
        let need = session.current.last.clone();
        for raw in SOLO_BOT_PHRASES {
            let Some(p) = parse_phrase(raw) else { continue };
            if p.first != need || session.used.contains(&p.normalized) {
                continue;
            }
            if let Some(meaning) = Self::curated_meaning(&p.display) {
                return Some((p, meaning));
            }
        }
        None
    }

        /// Bot chọn cụm nối tiếp tiếng cuối hiện tại, chưa dùng.
        /// Trả None khi Bot không nối được → người chơi thắng (+5⭐).
        pub fn bot_reply(session: &NoituSession) -> Option<Phrase> {
            let need = session.current.last.clone();
            for raw in SOLO_BOT_PHRASES {
                let Some(p) = parse_phrase(raw) else { continue };
                if p.first == need && !session.used.contains(&p.normalized) {
                    return Some(p);
                }
            }
            None
        }

        /// Bot đánh nước của nó (đã chọn bằng `bot_reply`).
        pub fn bot_play(&mut self, thread_id: &str, phrase: &Phrase) -> Result<PlayResult, &'static str> {
            self.play_inner(thread_id, "BOT", &phrase.display, false)
        }
    }

    // ── Nối Từ Tốc Độ (q) ───────────────────────────────────
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum QuickStatus {
        Active,
        Ended,
    }

    #[derive(Debug, Clone)]
    pub struct QuickSession {
        pub thread_id: String,
        pub player_id: String,
        pub player_name: String,
        pub status: QuickStatus,
        pub current: Phrase,
        pub used: HashSet<String>,
        pub score: u32,
        pub correct: u32,
        pub wrong: u32,
        pub deadline_ms: u64,
        pub started_at_ms: u64,
    }

    impl QuickSession {
        pub fn remaining_ms(&self, now: u64) -> u64 {
            self.deadline_ms.saturating_sub(now)
        }
    }

    #[derive(Debug, Clone)]
    pub struct QuickSubmit {
        pub session: QuickSession,
        pub ok: bool,
        pub code: &'static str, // "OK" | "WRONG_LINK" | "DUPLICATE" | "INVALID_PHRASE" | "TIME_UP"
        pub phrase: Option<Phrase>,
        pub expected: String,
        pub remaining_ms: u64,
        pub score: u32,
    }

    #[derive(Default)]
    pub struct QuickStore {
        sessions: HashMap<String, QuickSession>,
    }

    impl QuickStore {
        pub fn get(&self, thread_id: &str) -> Option<QuickSession> {
            self.sessions.get(thread_id).cloned()
        }
        pub fn is_active(&self, thread_id: &str) -> bool {
            self.sessions.get(thread_id).is_some_and(|s| s.status == QuickStatus::Active)
        }

        /// Mở ván tốc độ 60s. Mã lỗi: RUNNING.
        pub fn start(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<QuickSession, &'static str> {
            if self.is_active(thread_id) {
                return Err("RUNNING");
            }
            let now = now_ms();
            let start = random_start_phrase();
            let session = QuickSession {
                thread_id: thread_id.to_string(),
                player_id: uid.to_string(),
                player_name: crate::clean_name(name, "Người chơi"),
                status: QuickStatus::Active,
                current: start.clone(),
                used: HashSet::from([start.normalized.clone()]),
                score: 0,
                correct: 0,
                wrong: 0,
                deadline_ms: now + QUICK_DURATION_MS,
                started_at_ms: now,
            };
            self.sessions.insert(thread_id.to_string(), session.clone());
            Ok(session)
        }

        /// Nộp cụm. Đúng +1 điểm +1s; sai −5s (WRONG_LINK/DUPLICATE/
        /// INVALID_PHRASE). Hết giờ → TIME_UP và ván kết thúc.
        pub fn submit(&mut self, thread_id: &str, uid: &str, text: &str, now: u64) -> Result<QuickSubmit, &'static str> {
            let mut session = self.sessions.get(thread_id).cloned().ok_or("NO_GAME")?;
            if session.status != QuickStatus::Active {
                return Err("NO_GAME");
            }
            if session.player_id != uid {
                return Err("NOT_PLAYER");
            }
            if now >= session.deadline_ms {
                session.status = QuickStatus::Ended;
                self.sessions.insert(thread_id.to_string(), session.clone());
                return Ok(QuickSubmit {
                    session,
                    ok: false,
                    code: "TIME_UP",
                    phrase: None,
                    expected: String::new(),
                    remaining_ms: 0,
                    score: 0,
                });
            }
            let fail = |session: &mut QuickSession, code: &'static str, expected: String| QuickSubmit {
                session: session.clone(),
                ok: false,
                code,
                phrase: None,
                expected,
                remaining_ms: session.remaining_ms(now),
                score: session.score,
            };
            let Some(phrase) = parse_phrase(text) else {
                session.wrong += 1;
                session.deadline_ms = session.deadline_ms.saturating_sub(QUICK_WRONG_PENALTY_MS);
                if now >= session.deadline_ms {
                    session.status = QuickStatus::Ended;
                }
                let out = fail(&mut session, "INVALID_PHRASE", String::new());
                self.sessions.insert(thread_id.to_string(), session);
                return Ok(out);
            };
            if phrase.first != session.current.last {
                session.wrong += 1;
                session.deadline_ms = session.deadline_ms.saturating_sub(QUICK_WRONG_PENALTY_MS);
                if now >= session.deadline_ms {
                    session.status = QuickStatus::Ended;
                }
                let expected = session.current.last.clone();
                let out = fail(&mut session, "WRONG_LINK", expected);
                self.sessions.insert(thread_id.to_string(), session);
                return Ok(out);
            }
            if session.used.contains(&phrase.normalized) {
                session.wrong += 1;
                session.deadline_ms = session.deadline_ms.saturating_sub(QUICK_WRONG_PENALTY_MS);
                if now >= session.deadline_ms {
                    session.status = QuickStatus::Ended;
                }
                let out = fail(&mut session, "DUPLICATE", String::new());
                self.sessions.insert(thread_id.to_string(), session);
                return Ok(out);
            }
            session.current = phrase.clone();
            session.used.insert(phrase.normalized.clone());
            session.score += 1;
            session.correct += 1;
            session.deadline_ms = session.deadline_ms.saturating_add(QUICK_CORRECT_BONUS_MS);
            let out = QuickSubmit {
                session: session.clone(),
                ok: true,
                code: "OK",
                phrase: Some(phrase),
                expected: String::new(),
                remaining_ms: session.remaining_ms(now),
                score: session.score,
            };
            self.sessions.insert(thread_id.to_string(), session);
            Ok(out)
        }

        /// Hết giờ (timer trong fun.rs gọi khi tới deadline). Trả session đã kết thúc.
        pub fn expire(&mut self, thread_id: &str, now: u64) -> Option<QuickSession> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.status != QuickStatus::Active || now < session.deadline_ms {
                return None;
            }
            session.status = QuickStatus::Ended;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some(session)
        }

        pub fn stop(&mut self, thread_id: &str, uid: &str) -> Option<QuickSession> {
            let mut session = self.sessions.get(thread_id).cloned()?;
            if session.status != QuickStatus::Active || session.player_id != uid {
                return None;
            }
            session.status = QuickStatus::Ended;
            self.sessions.insert(thread_id.to_string(), session.clone());
            Some(session)
        }

        pub fn remove(&mut self, thread_id: &str) -> bool {
            self.sessions.remove(thread_id).is_some()
        }
    }

    // ── Phòng Nối Từ PvP (room) ─────────────────────────────
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RoomStatus {
        Waiting,
        Active,
        Finished,
    }

    #[derive(Debug, Clone)]
    pub struct NoituRoom {
        pub code: String,
        pub thread_id: String,
        pub owner_id: String,
        pub owner_name: String,
        pub status: RoomStatus,
        pub players: Vec<NoituPlayer>,
        pub game: Option<NoituSession>,
    }

    #[derive(Default)]
    pub struct NoituRoomStore {
        rooms: HashMap<String, NoituRoom>, // key = mã phòng
        by_thread: HashMap<String, String>, // thread_id -> mã phòng
    }

    fn room_code() -> String {
        use rand::Rng;
        const CHARS: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
        let mut rng = rand::thread_rng();
        (0..4).map(|_| CHARS[rng.gen_range(0..CHARS.len())] as char).collect()
    }

    impl NoituRoomStore {
        pub fn get(&self, thread_id: &str) -> Option<NoituRoom> {
            let code = self.by_thread.get(thread_id)?;
            self.rooms.get(code).cloned()
        }

        /// Tạo phòng. Mã lỗi: ROOM_EXISTS.
        pub fn create(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<NoituRoom, &'static str> {
            if let Some(existing) = self.get(thread_id) {
                if existing.status != RoomStatus::Finished {
                    return Err("ROOM_EXISTS");
                }
            }
            let mut code = room_code();
            for _ in 0..16 {
                if !self.rooms.contains_key(&code) {
                    break;
                }
                code = room_code();
            }
            if self.rooms.contains_key(&code) {
                return Err("CODE_GENERATION_FAILED");
            }
            let room = NoituRoom {
                code: code.clone(),
                thread_id: thread_id.to_string(),
                owner_id: uid.to_string(),
                owner_name: crate::clean_name(name, "Người chơi"),
                status: RoomStatus::Waiting,
                players: vec![NoituPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), points: 0 }],
                game: None,
            };
            self.by_thread.insert(thread_id.to_string(), code.clone());
            self.rooms.insert(code, room.clone());
            Ok(room)
        }

        /// Vào phòng theo mã. Mã lỗi: ROOM_NOT_FOUND / WRONG_GROUP /
        /// NOT_WAITING / ALREADY_JOINED / FULL.
        pub fn join(&mut self, thread_id: &str, code: &str, uid: &str, name: &str) -> Result<(NoituRoom, NoituPlayer), &'static str> {
            let code = code.trim().to_uppercase();
            let mut room = self.rooms.get(&code).cloned().ok_or("ROOM_NOT_FOUND")?;
            if room.thread_id != thread_id {
                return Err("WRONG_GROUP");
            }
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.players.iter().any(|p| p.uid == uid) {
                return Err("ALREADY_JOINED");
            }
            if room.players.len() >= ROOM_MAX_PLAYERS {
                return Err("FULL");
            }
            let player = NoituPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), points: 0 };
            room.players.push(player.clone());
            self.rooms.insert(code, room.clone());
            Ok((room, player))
        }

        /// Chủ phòng bắt đầu (cần ≥ 2 người). Mã lỗi: NO_ROOM /
        /// NOT_OWNER / NEED_TWO_PLAYERS / NOT_WAITING.
        pub fn start(&mut self, thread_id: &str, uid: &str) -> Result<NoituRoom, &'static str> {
            let mut room = self.get(thread_id).ok_or("NO_ROOM")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if room.players.len() < 2 {
                return Err("NEED_TWO_PLAYERS");
            }
            let now = now_ms();
            let start = random_start_phrase();
            let mut game = NoituSession {
                thread_id: thread_id.to_string(),
                owner_id: room.owner_id.clone(),
                owner_name: room.owner_name.clone(),
                mode: NoituMode::Classic,
                status: NoituStatus::Active,
                players: room.players.clone(),
                turn_uid: room.owner_id.clone(),
                current: start.clone(),
                used: HashSet::from([start.normalized.clone()]),
                history: vec![start.display.clone()],
                moves: 0,
                started_at_ms: now,
                last_move_at_ms: now,
                human_uid: String::new(),
                bot_uid: String::new(),
                wrong_attempts: 0,
                score: 0,
                turn_deadline_ms: None,
                turn_token: 0,
            };
            // Lượt đầu là chủ phòng; điểm của game đồng bộ về room.
            let _ = &mut game;
            room.game = Some(game);
            room.status = RoomStatus::Active;
            self.rooms.insert(room.code.clone(), room.clone());
            Ok(room)
        }

        fn game_mut(&mut self, thread_id: &str) -> Result<NoituRoom, &'static str> {
            let room = self.get(thread_id).ok_or("NO_GAME")?;
            if room.status != RoomStatus::Active || room.game.is_none() {
                return Err("NO_GAME");
            }
            Ok(room)
        }

        /// Đánh một cụm trong phòng. Mã lỗi như `NoituStore::play`.
        pub fn play(&mut self, thread_id: &str, uid: &str, text: &str) -> Result<PlayResult, &'static str> {
            let mut room = self.game_mut(thread_id)?;
            let mut game = room.game.clone().ok_or("NO_GAME")?;
            let idx = game.players.iter().position(|p| p.uid == uid).ok_or("NOT_JOINED")?;
            if game.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let phrase = parse_phrase(text).ok_or("INVALID_PHRASE")?;
            if phrase.first != game.current.last {
                return Err("WRONG_LINK");
            }
            if game.used.contains(&phrase.normalized) {
                return Err("DUPLICATE");
            }
            game.players[idx].points += 1;
            let points = game.players[idx].points;
            game.current = phrase.clone();
            game.used.insert(phrase.normalized.clone());
            game.history.push(phrase.display.clone());
            game.moves += 1;
            game.last_move_at_ms = now_ms();
            let next_idx = (idx + 1) % game.players.len();
            game.turn_uid = game.players[next_idx].uid.clone();
            let next_player = game.players.get(next_idx).cloned();
            room.players = game.players.clone();
            room.game = Some(game.clone());
            self.rooms.insert(room.code.clone(), room);
            Ok(PlayResult { session: game, phrase, points, next_player })
        }

        pub fn pass(&mut self, thread_id: &str, uid: &str) -> Result<PlayResult, &'static str> {
            let mut room = self.game_mut(thread_id)?;
            let mut game = room.game.clone().ok_or("NO_GAME")?;
            let idx = game.players.iter().position(|p| p.uid == uid).ok_or("NOT_JOINED")?;
            if game.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let next_idx = (idx + 1) % game.players.len();
            game.turn_uid = game.players[next_idx].uid.clone();
            let next_player = game.players.get(next_idx).cloned();
            let phrase = game.current.clone();
            room.game = Some(game.clone());
            self.rooms.insert(room.code.clone(), room);
            Ok(PlayResult { session: game, phrase, points: 0, next_player })
        }

        /// Rời phòng. Trong lúc chờ: rời khỏi danh sách (chủ phòng thì
        /// chuyển chủ; hết người thì hủy phòng). Trong ván: rời khỏi
        /// game; còn < 2 người thì ván kết thúc (game_over = true).
        pub fn leave(&mut self, thread_id: &str, uid: &str) -> Result<(NoituRoom, NoituPlayer, bool), &'static str> {
            let mut room = self.get(thread_id).ok_or("NO_ROOM")?;
            match room.status {
                RoomStatus::Waiting => {
                    let idx = room.players.iter().position(|p| p.uid == uid).ok_or("NOT_PLAYER")?;
                    let player = room.players.remove(idx);
                    if room.owner_id == uid {
                        if let Some(next) = room.players.first() {
                            room.owner_id = next.uid.clone();
                            room.owner_name = next.name.clone();
                        }
                    }
                    if room.players.is_empty() {
                        self.rooms.remove(&room.code);
                        self.by_thread.remove(thread_id);
                        return Ok((room, player, true));
                    }
                    self.rooms.insert(room.code.clone(), room.clone());
                    Ok((room, player, false))
                }
                RoomStatus::Active => {
                    let mut game = room.game.clone().ok_or("NO_GAME")?;
                    let idx = game.players.iter().position(|p| p.uid == uid).ok_or("NOT_JOINED")?;
                    let player = game.players.remove(idx);
                    if game.turn_uid == uid {
                        game.turn_uid = game.players.first().map(|p| p.uid.clone()).unwrap_or_default();
                    }
                    if game.owner_id == uid {
                        if let Some(next) = game.players.first() {
                            game.owner_id = next.uid.clone();
                            game.owner_name = next.name.clone();
                            room.owner_id = next.uid.clone();
                            room.owner_name = next.name.clone();
                        }
                    }
                    let game_over = game.players.len() < 2;
                    if game_over {
                        game.status = NoituStatus::Ended;
                    }
                    room.players = game.players.clone();
                    room.game = Some(game);
                    if game_over {
                        room.status = RoomStatus::Finished;
                        self.rooms.remove(&room.code);
                        self.by_thread.remove(thread_id);
                    } else {
                        self.rooms.insert(room.code.clone(), room.clone());
                    }
                    Ok((room, player, game_over))
                }
                RoomStatus::Finished => Err("NO_ROOM"),
            }
        }

        /// Hủy phòng (chủ phòng). Mã lỗi: NO_ROOM / NOT_OWNER.
        pub fn stop(&mut self, thread_id: &str, uid: &str) -> Result<NoituRoom, &'static str> {
            let room = self.get(thread_id).ok_or("NO_ROOM")?;
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            self.rooms.remove(&room.code);
            self.by_thread.remove(thread_id);
            Ok(room)
        }

        pub fn finish(&mut self, thread_id: &str) -> Option<NoituRoom> {
            let room = self.get(thread_id)?;
            self.rooms.remove(&room.code);
            self.by_thread.remove(thread_id);
            Some(room)
        }
    }
}

/// Sâm Lốc — port từ `plugins/commands/sam.js` +
/// `native/game-core-rs/src/sam_engine.rs`, `sam_service.rs`,
/// `sam_settlement.rs`.
///
/// Luật: 2–4 người, 10 lá mỗi người, chỉ so số (không so chất).
/// Bộ: lẻ, đôi, sám cô, sảnh ≥3 (không chứa 2), tứ quý.
/// Tứ quý chặt được 2 và tứ quý nhỏ hơn. Không được đánh 2 làm lá cuối.
/// Báo Sâm trước nước đầu: báo thành công ăn 20 cược/mỗi nhà;
/// bị chặn 1 lần là lủng, đền 20 cược × (số người − 1) cho người chặn.
/// Tới trắng (sảnh rồng 10 lá > tứ quý 2 > 10 lá cùng màu > 3 sám cô
/// > 5 đôi) ăn 20 cược/mỗi nhà. Cóng 15 cược; thối 2: 15 cược/lá;
/// thối tứ quý: 15 cược/bộ; chặt 2/tứ quý: 15 cược, chặt chồng cộng dồn.
/// Chưa port: ký quỹ ví (escrow 250×cược), đếm ngược start 10s,
/// gửi bài riêng qua Zalo (fun.rs gửi text thay thế), đồng bộ store.
pub mod sam {
    use crate::cards::*;
    use crate::escrow::RoomEscrow;
    use crate::now_ms;
    use rand::Rng;
    use std::collections::{HashMap, HashSet};

    pub const MIN_PLAYERS: usize = 2;
    pub const MAX_PLAYERS: usize = 4;
    pub const HAND_SIZE: usize = 10;
    pub const DEFAULT_STAKE: i64 = 300;
    pub const TURN_TIMEOUT_MS: u64 = 60_000;
    /// Đếm ngược khi chủ bàn bấm start (JS `START_COUNTDOWN_MS`, sam.js:18).
    pub const START_COUNTDOWN_MS: u64 = 10_000;
    /// Sảnh chờ tự hủy sau 5 phút không đủ người (JS `LOBBY_TIMEOUT_MS`,
    /// `samRustAdapter.js:23` — `scheduleLobbyCleanup` khi mở bàn).
    pub const LOBBY_TIMEOUT_MS: u64 = 5 * 60_000;
    pub const CHOP_BET_MULTIPLIER: i64 = 15;
    pub const WHITE_SAM_MULTIPLIER: i64 = 20;

    pub fn suit_weight(suit: Suit) -> i32 {
        suit.sam_weight()
    }

    pub fn parse_card_code(value: &str) -> Option<Card> {
        let source = value.trim().to_ascii_lowercase();
        let (rank_text, suit_text) = if let Some(rest) = source.strip_prefix("10") {
            ("10", rest)
        } else {
            let mut chars = source.chars();
            let rank = chars.next()?;
            let rest: String = chars.collect();
            if !matches!(rank, '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
                return None;
            }
            return build_card(&rank.to_string(), &rest);
        };
        build_card(rank_text, suit_text)
    }

    fn build_card(rank_text: &str, suit_text: &str) -> Option<Card> {
        let rank = match rank_text {
            "j" => 11,
            "q" => 12,
            "k" => 13,
            "a" => 14,
            "2" => 15,
            _ => rank_text.parse::<u8>().ok()?,
        };
        let suit = match suit_text {
            "t" => Suit::Clubs,
            "b" | "ch" | "r" | "c" => Suit::from_code(suit_text)?,
            _ => return None,
        };
        Card::new(rank, suit)
    }

    pub fn analyze_combo(input: Vec<Card>) -> Option<Combo> {
        let cards = sort_hand_sam(input);
        if cards.is_empty() || cards.iter().any(|c| !(3..=15).contains(&c.rank)) {
            return None;
        }
        let mut counts: Vec<(u8, usize)> = Vec::new();
        for card in &cards {
            if let Some((_, n)) = counts.iter_mut().find(|(r, _)| *r == card.rank) {
                *n += 1;
            } else {
                counts.push((card.rank, 1));
            }
        }
        counts.sort_by_key(|(r, _)| *r);
        let ranks: Vec<u8> = counts.iter().map(|(r, _)| *r).collect();
        let mut kind = None;
        let mut main_rank = cards.last()?.rank;
        if cards.len() == 1 {
            kind = Some(ComboKind::Single);
        } else if cards.len() == 2 && counts.len() == 1 {
            kind = Some(ComboKind::Pair);
        } else if cards.len() == 3 && counts.len() == 1 {
            kind = Some(ComboKind::Triple);
        } else if cards.len() == 4 && counts.len() == 1 {
            kind = Some(ComboKind::FourKind);
        } else if cards.len() >= 3
            && counts.len() == cards.len()
            && !ranks.contains(&15)
            && ranks.iter().enumerate().all(|(i, r)| i == 0 || *r == ranks[i - 1] + 1)
        {
            kind = Some(ComboKind::Straight);
            main_rank = *ranks.last()?;
        }
        let kind = kind?;
        let high_suit = cards.iter().map(|c| suit_weight(c.suit)).max().unwrap_or(-1);
        Some(Combo { kind, length: cards.len(), main_rank, high_suit, cards })
    }

    pub fn can_beat(candidate: &Combo, current: Option<&Combo>) -> bool {
        let Some(current) = current else { return true };
        if candidate.kind == ComboKind::FourKind
            && current.kind == ComboKind::Single
            && current.main_rank == 15
        {
            return true;
        }
        if candidate.kind == ComboKind::FourKind && current.kind == ComboKind::FourKind {
            return candidate.main_rank > current.main_rank;
        }
        if candidate.kind != current.kind || candidate.length != current.length {
            return false;
        }
        candidate.main_rank > current.main_rank
    }

    #[derive(Debug, Clone)]
    pub struct Validation {
        pub ok: bool,
        pub code: &'static str,
        pub combo: Option<Combo>,
    }

    fn invalid(code: &'static str) -> Validation {
        Validation { ok: false, code, combo: None }
    }

    /// Kiểm tra nước đánh hợp lệ so với tay bài + bộ trên bàn.
    pub fn validate_play(hand: &[Card], input: Vec<Card>, current: Option<&Combo>) -> Validation {
        let selected = sort_hand_sam(input);
        if selected.is_empty() {
            return invalid("EMPTY_PLAY");
        }
        let mut seen = HashSet::new();
        if selected.iter().any(|c| !seen.insert(c.id())) {
            return invalid("DUPLICATE_CARD");
        }
        let hand_ids: HashSet<String> = hand.iter().map(|c| c.id()).collect();
        if selected.iter().any(|c| !hand_ids.contains(&c.id())) {
            return invalid("CARD_NOT_IN_HAND");
        }
        let Some(combo) = analyze_combo(selected) else {
            return invalid("INVALID_COMBINATION");
        };
        if let Some(current) = current {
            if !can_beat(&combo, Some(current)) {
                return Validation { ok: false, code: "CANNOT_BEAT", combo: Some(combo) };
            }
        }
        Validation { ok: true, code: "OK", combo: Some(combo) }
    }

    /// Tới trắng, theo thứ tự ưu tiên bản JS.
    pub fn detect_white_hand(hand: &[Card]) -> Option<&'static str> {
        let cards = sort_hand_sam(hand.to_vec());
        if cards.len() != HAND_SIZE {
            return None;
        }
        let mut counts: Vec<(u8, usize)> = Vec::new();
        for card in &cards {
            if let Some((_, n)) = counts.iter_mut().find(|(r, _)| *r == card.rank) {
                *n += 1;
            } else {
                counts.push((card.rank, 1));
            }
        }
        counts.sort_by_key(|(r, _)| *r);
        let ranks: Vec<u8> = counts.iter().map(|(r, _)| *r).collect();
        let mut kinds: Vec<&'static str> = Vec::new();
        if ranks.len() == 10
            && !ranks.contains(&15)
            && ranks.iter().enumerate().all(|(i, r)| i == 0 || *r == ranks[i - 1] + 1)
        {
            kinds.push("longStraight");
        }
        if counts.iter().any(|(r, n)| *r == 15 && *n == 4) {
            kinds.push("fourTwos");
        }
        let is_red = |s: Suit| s != Suit::Spades && s != Suit::Clubs;
        if cards.iter().all(|c| is_red(c.suit)) || cards.iter().all(|c| !is_red(c.suit)) {
            kinds.push("sameColor");
        }
        if counts.iter().filter(|(_, n)| *n == 3).count() >= 3 {
            kinds.push("threeTriples");
        }
        let pair_units: usize = counts.iter().map(|(_, n)| n / 2).sum();
        if pair_units >= 5 {
            kinds.push("fivePairs");
        }
        ["longStraight", "fourTwos", "sameColor", "threeTriples", "fivePairs"]
            .iter()
            .find(|k| kinds.contains(k))
            .copied()
    }

    pub fn white_hand_label(kind: &str) -> &'static str {
        match kind {
            "longStraight" => "Sảnh rồng 10 lá",
            "fourTwos" => "Tứ quý 2",
            "sameColor" => "10 lá cùng màu",
            "threeTriples" => "3 sám cô",
            "fivePairs" => "5 đôi",
            _ => "Tới trắng",
        }
    }

    fn white_hand_priority(kind: &str) -> i32 {
        match kind {
            "longStraight" => 0,
            "fourTwos" => 1,
            "sameColor" => 2,
            "threeTriples" => 3,
            "fivePairs" => 4,
            _ => -1,
        }
    }

    fn white_hand_score(hand: &[Card], kind: &str) -> u8 {
        let cards = sort_hand_sam(hand.to_vec());
        let mut counts: Vec<(u8, usize)> = Vec::new();
        for card in &cards {
            if let Some((_, n)) = counts.iter_mut().find(|(r, _)| *r == card.rank) {
                *n += 1;
            } else {
                counts.push((card.rank, 1));
            }
        }
        cards
            .iter()
            .filter(|card| {
                let count = counts.iter().find(|(r, _)| *r == card.rank).map(|(_, n)| *n).unwrap_or(0);
                if kind == "threeTriples" {
                    count == 3
                } else if kind == "fivePairs" {
                    count >= 2
                } else {
                    true
                }
            })
            .map(|c| c.rank)
            .max()
            .unwrap_or(0)
    }

    /// So 2 tay tới trắng: ưu tiên loại trước, rồi điểm.
    pub fn compare_white_hands(a: &[Card], ka: &str, b: &[Card], kb: &str) -> i32 {
        let p = white_hand_priority(ka) - white_hand_priority(kb);
        if p != 0 {
            return p;
        }
        white_hand_score(a, ka) as i32 - white_hand_score(b, kb) as i32
    }

    // ── Parse nước đánh từ text (như sam_parse_play_text_inner) ──
    fn normalize_text(value: &str) -> String {
        crate::noitu::strip_diacritics(value).to_lowercase()
    }

    fn is_play_sep(c: char) -> bool {
        c.is_whitespace() || matches!(c, ',' | ';' | '.' | '+' | '/' | '|')
    }

    /// Parse text thành các lá bài. Mã lỗi: EMPTY_PLAY / INVALID_SELECTION /
    /// NOT_ENOUGH_CARDS / INVALID_STRAIGHT / UNRECOGNIZED_PLAY /
    /// INVALID_CARD / DUPLICATE_CARD / CARD_NOT_IN_HAND.
    pub fn parse_play_text(hand: &[Card], input: &str) -> Result<Vec<Card>, &'static str> {
        let normalized = normalize_text(input);
        let mut source = normalized.as_str();
        for prefix in ["danh", "play"] {
            if let Some(rest) = source.strip_prefix(prefix) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    source = rest.trim_start();
                    break;
                }
            }
        }
        source = source.trim();
        if source.is_empty() {
            return Err("EMPTY_PLAY");
        }
        // chon 1,2 — chọn theo vị trí trên tay (đã sắp xếp).
        for alias in ["chon", "select", "vitri", "vi tri"] {
            if let Some(rest) = source.strip_prefix(alias) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    let tokens: Vec<&str> = rest
                        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
                        .filter(|t| !t.is_empty())
                        .collect();
                    if tokens.is_empty() {
                        return Err("INVALID_SELECTION");
                    }
                    let sorted = sort_hand_sam(hand.to_vec());
                    let mut indexes = Vec::new();
                    for token in tokens {
                        let Ok(n) = token.parse::<usize>() else { return Err("INVALID_SELECTION") };
                        if n < 1 || n > sorted.len() || indexes.contains(&(n - 1)) {
                            return Err("INVALID_SELECTION");
                        }
                        indexes.push(n - 1);
                    }
                    let cards = sort_hand_sam(indexes.into_iter().map(|i| sorted[i]).collect());
                    return Ok(cards);
                }
            }
        }
        // doi/sam/tuquy theo số.
        for (aliases, required, exact) in [
            (&["doi", "pair"][..], 2usize, false),
            (&["samco", "sam co", "sam", "triple"][..], 3usize, false),
            (&["tuquy", "tu quy", "four"][..], 4usize, true),
        ] {
            for alias in aliases {
                if let Some(rest) = source.strip_prefix(alias) {
                    if let Some(rank) = parse_rank_token(rest.trim()) {
                        let mut cards: Vec<Card> =
                            sort_hand_sam(hand.to_vec()).into_iter().filter(|c| c.rank == rank).collect();
                        let valid = if exact { cards.len() == required } else { cards.len() >= required };
                        if !valid {
                            return Err("NOT_ENOUGH_CARDS");
                        }
                        if !exact {
                            cards = cards.into_iter().rev().take(required).collect();
                        }
                        return Ok(sort_hand_sam(cards));
                    }
                }
            }
        }
        // sanh 345 / straight.
        for prefix in ["sanh", "straight"] {
            if let Some(rest) = source.strip_prefix(prefix) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    let compact: String = rest
                        .chars()
                        .filter(|c| !(c.is_whitespace() || matches!(c, ',' | '.' | '_' | '-')))
                        .collect();
                    let chars: Vec<char> = compact.chars().collect();
                    let mut ranks = Vec::new();
                    let mut i = 0usize;
                    let mut bad = false;
                    while i < chars.len() {
                        let token = if chars[i] == '1' && chars.get(i + 1) == Some(&'0') {
                            i += 2;
                            "10".to_string()
                        } else {
                            let t = chars[i].to_string();
                            i += 1;
                            t
                        };
                        match parse_rank_token(&token) {
                            Some(r) => ranks.push(r),
                            None => {
                                bad = true;
                                break;
                            }
                        }
                    }
                    let invalid_seq = bad
                        || ranks.len() < 3
                        || ranks.contains(&15)
                        || ranks.iter().enumerate().any(|(p, r)| p > 0 && *r != ranks[p - 1] + 1);
                    if invalid_seq {
                        return Err("INVALID_STRAIGHT");
                    }
                    let sorted = sort_hand_sam(hand.to_vec());
                    let mut selected = Vec::new();
                    for rank in ranks {
                        let Some(card) = sorted.iter().rev().find(|c| c.rank == rank) else {
                            return Err("NOT_ENOUGH_CARDS");
                        };
                        selected.push(*card);
                    }
                    return Ok(sort_hand_sam(selected));
                }
            }
        }
        // Mã lá trực tiếp: 3b 10ch ac ...
        let chars: Vec<char> = source.chars().collect();
        let mut i = 0usize;
        let mut cards = Vec::new();
        while i < chars.len() {
            if is_play_sep(chars[i]) {
                i += 1;
                continue;
            }
            let rank_token = if chars[i] == '1' && chars.get(i + 1) == Some(&'0') {
                i += 2;
                "10".to_string()
            } else if matches!(chars[i], '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
                let t = chars[i].to_string();
                i += 1;
                t
            } else {
                return Err("UNRECOGNIZED_PLAY");
            };
            let suit_token = if chars.get(i) == Some(&'c') && chars.get(i + 1) == Some(&'h') {
                i += 2;
                "ch".to_string()
            } else if chars.get(i).is_some_and(|c| matches!(c, 'b' | 'r' | 'c' | 't')) {
                let t = chars[i].to_string();
                i += 1;
                t
            } else {
                return Err("UNRECOGNIZED_PLAY");
            };
            let Some(card) = parse_card_code(&format!("{rank_token}{suit_token}")) else {
                return Err("INVALID_CARD");
            };
            cards.push(card);
        }
        if cards.is_empty() {
            return Err("UNRECOGNIZED_PLAY");
        }
        let mut seen = HashSet::new();
        if cards.iter().any(|c| !seen.insert(c.id())) {
            return Err("DUPLICATE_CARD");
        }
        let hand_ids: HashSet<String> = hand.iter().map(|c| c.id()).collect();
        if cards.iter().any(|c| !hand_ids.contains(&c.id())) {
            return Err("CARD_NOT_IN_HAND");
        }
        Ok(sort_hand_sam(cards))
    }

    // ── Room / state machine ────────────────────────────────
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RoomStatus {
        Waiting,
        Playing,
        Finished,
    }

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SamStatus {
        None,
        Called,
        Success,
        Failed,
    }

    #[derive(Debug, Clone)]
    pub struct SamPlayer {
        pub uid: String,
        pub name: String,
        pub place: u32,
    }

    #[derive(Debug, Clone)]
    pub struct Transfer {
        pub from: String,
        pub to: String,
        pub amount: i64,
        pub reason: String,
    }

    #[derive(Debug, Clone, Default)]
    pub struct Settlement {
        pub stake: i64,
        pub winner_uid: String,
        pub transfers: Vec<Transfer>,
        /// Số xu ròng mỗi người (âm = mất, dương = được). Tổng = 0.
        pub net: HashMap<String, i64>,
    }

    #[derive(Debug, Clone)]
    pub struct SamRoom {
        pub id: String, // mã bàn 5 chữ số
        pub thread_id: String,
        pub status: RoomStatus,
        pub owner_id: String,
        pub owner_name: String,
        pub players: Vec<SamPlayer>,
        pub hands: HashMap<String, Vec<Card>>,
        pub turn_uid: String,
        pub current_combo: Option<Combo>,
        pub last_play_uid: String,
        pub last_play: Option<Combo>,
        pub passed: HashSet<String>,
        pub played_by_uid: HashMap<String, u32>,
        pub sam_status: SamStatus,
        pub sam_caller_uid: String,
        pub sam_blocked_by_uid: String,
        pub sam_caller_played: bool,
        pub white_hand: Option<(String, String)>, // (uid, loại)
        pub chop_events: Vec<Transfer>,
        pub bao_one_violations: Vec<Transfer>,
        pub stake: i64,
        pub bet: i64,
        pub winner_uid: String,
        pub results: Vec<(String, String, u32, usize)>, // (uid, name, hạng, lá còn)
        pub settlement: Option<Settlement>,
        pub played_count: u32,
        pub turn_deadline_ms: Option<u64>,
        pub turn_token: u64,
        pub game_token: String,
        pub previous_winner_uid: String,
        pub created_at_ms: u64,
        /// Hạn đếm ngược bắt đầu ván (ms epoch) — `Some` khi chủ bàn đã
        /// bấm start và đang đếm ngược 10s (JS `room.startCountdownAt`).
        /// Trong lúc này không ai được vào/rời bàn (JS `scheduleStartCountdown`).
        pub start_countdown_at_ms: Option<u64>,
        /// Người đã bấm start (để `complete_countdown` chia bài đúng chủ bàn).
        pub start_countdown_by: String,
        /// Hạn hủy sảnh chờ (ms epoch) — `Some` từ lúc mở bàn tới khi
        /// bắt đầu đếm ngược; hết hạn mà chưa đủ người thì hủy bàn.
        pub lobby_deadline_ms: Option<u64>,
        /// Token vé sảnh chờ — timer cũ tự vô hiệu khi token/hạn đổi.
        pub lobby_token: u64,
        /// Trạng thái ký quỹ ví (đợt 3): tiền giữ/trả/hoàn theo ván.
        pub escrow: RoomEscrow,
    }

    impl SamRoom {
        pub fn hand_count(&self, uid: &str) -> usize {
            self.hands.get(uid).map(|h| h.len()).unwrap_or(0)
        }
        /// Số giây đếm ngược còn lại (làm tròn lên như JS
        /// `Math.ceil((startCountdownAt - Date.now()) / 1000)`); 0 khi
        /// không đếm ngược.
        pub fn countdown_remaining_secs(&self) -> u64 {
            match self.start_countdown_at_ms {
                Some(deadline) => deadline.saturating_sub(now_ms()).div_ceil(1000),
                None => 0,
            }
        }
        pub fn player_name(&self, uid: &str) -> String {
            self.players.iter().find(|p| p.uid == uid).map(|p| p.name.clone()).unwrap_or_else(|| "Người chơi".to_string())
        }
        pub fn is_player(&self, uid: &str) -> bool {
            self.players.iter().any(|p| p.uid == uid)
        }
    }

    #[derive(Debug, Clone)]
    pub struct PlayOutcome {
        pub room: SamRoom,
        pub combo: Combo,
        /// true khi nước này làm Báo Sâm thất bại (lủng Sâm).
        pub sam_lung: bool,
        pub finished: bool,
    }

    #[derive(Debug, Clone)]
    pub struct PassOutcome {
        pub room: SamRoom,
        /// true khi vòng đã hết người chặn, người đánh cuối mở vòng mới.
        pub round_cleared: bool,
    }

    #[derive(Debug, Clone)]
    pub struct TimeoutOutcome {
        pub room: SamRoom,
        /// "play" | "pass"
        pub action: &'static str,
        pub combo: Option<Combo>,
        pub finished: bool,
    }

    #[derive(Debug, Clone)]
    pub struct LeaveOutcome {
        pub room: SamRoom,
        /// true khi bàn chờ bị hủy (chủ phòng rời / owner rời).
        pub cancelled: bool,
        pub finished: bool,
    }

    /// Vé hẹn hủy sảnh chờ Sâm — theo mẫu `caro::LobbyTicket` (không có
    /// `generation`: Sâm không có trường đó; token + hạn là đủ để timer
    /// cũ tự vô hiệu).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SamLobbyTicket {
        pub deadline_ms: u64,
        pub token: u64,
    }

    #[derive(Default)]
    pub struct SamStore {
        rooms_by_thread: HashMap<String, SamRoom>,
        rooms_by_code: HashMap<String, String>, // mã bàn -> thread_id
    }

    fn room_code_5() -> String {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        (0..5).map(|_| rng.gen_range(0..10).to_string()).collect::<Vec<_>>().join("")
    }

    impl SamStore {
        pub fn get(&self, thread_id: &str) -> Option<SamRoom> {
            self.rooms_by_thread.get(thread_id).cloned()
        }
        /// Dời deadline lượt hiện tại (dùng cho test timer: hẹn deadline
        /// gần để timer chạy thật mà không phải chờ đủ 60 giây).
        pub fn set_turn_deadline(&mut self, thread_id: &str, deadline_ms: u64) -> bool {
            match self.rooms_by_thread.get_mut(thread_id) {
                Some(room) => {
                    room.turn_deadline_ms = Some(deadline_ms);
                    true
                }
                None => false,
            }
        }
        /// Dời hạn đếm ngược bắt đầu ván (dùng cho test timer: hẹn hạn
        /// gần để timer đếm ngược chạy thật mà không chờ đủ 10 giây).
        pub fn set_countdown_deadline(&mut self, thread_id: &str, deadline_ms: u64) -> bool {
            match self.rooms_by_thread.get_mut(thread_id) {
                Some(room) => {
                    room.start_countdown_at_ms = Some(deadline_ms);
                    true
                }
                None => false,
            }
        }
        /// Dời hạn hủy sảnh chờ (dùng cho test timer: hẹn hạn gần để
        /// timer lobby chạy thật mà không chờ đủ 5 phút).
        pub fn set_lobby_deadline(&mut self, thread_id: &str, deadline_ms: u64) -> bool {
            match self.rooms_by_thread.get_mut(thread_id) {
                Some(room) => {
                    room.lobby_deadline_ms = Some(deadline_ms);
                    true
                }
                None => false,
            }
        }
        pub fn get_by_code(&self, code: &str) -> Option<SamRoom> {
            let thread = self.rooms_by_code.get(code)?;
            self.rooms_by_thread.get(thread).cloned()
        }
        pub fn is_busy(&self, thread_id: &str) -> bool {
            self.rooms_by_thread.get(thread_id).is_some_and(|r| r.status != RoomStatus::Finished)
        }
        pub fn remove(&mut self, thread_id: &str) -> bool {
            if let Some(room) = self.rooms_by_thread.remove(thread_id) {
                self.rooms_by_code.remove(&room.id);
                true
            } else {
                false
            }
        }

        /// Ghi đè trạng thái ký quỹ của bàn (handler reserve/refund xong).
        pub fn set_escrow(&mut self, thread_id: &str, escrow: RoomEscrow) -> bool {
            let Some(mut room) = self.rooms_by_thread.get(thread_id).cloned() else {
                return false;
            };
            room.escrow = escrow;
            self.save(room);
            true
        }
        /// Khôi phục bàn đã lưu bền (restore sau restart) — ghi đè bàn RAM
        /// cùng thread (nếu có) rồi trả bàn đã khôi phục.
        pub fn restore(&mut self, room: SamRoom) -> SamRoom {
            self.save(room.clone());
            room
        }
        fn save(&mut self, room: SamRoom) {
            self.rooms_by_code.insert(room.id.clone(), room.thread_id.clone());
            self.rooms_by_thread.insert(room.thread_id.clone(), room);
        }

        /// Mở bàn. Mã lỗi: RUNNING.
        pub fn create(&mut self, thread_id: &str, uid: &str, name: &str, previous_winner_uid: &str) -> Result<SamRoom, &'static str> {
            if self.is_busy(thread_id) {
                return Err("RUNNING");
            }
            let mut id = room_code_5();
            for _ in 0..20 {
                if !self.rooms_by_code.contains_key(&id) {
                    break;
                }
                id = room_code_5();
            }
            let room = SamRoom {
                id,
                thread_id: thread_id.to_string(),
                status: RoomStatus::Waiting,
                owner_id: uid.to_string(),
                owner_name: crate::clean_name(name, "Người chơi"),
                players: vec![SamPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), place: 0 }],
                hands: HashMap::new(),
                turn_uid: String::new(),
                current_combo: None,
                last_play_uid: String::new(),
                last_play: None,
                passed: HashSet::new(),
                played_by_uid: HashMap::new(),
                sam_status: SamStatus::None,
                sam_caller_uid: String::new(),
                sam_blocked_by_uid: String::new(),
                sam_caller_played: false,
                white_hand: None,
                chop_events: Vec::new(),
                bao_one_violations: Vec::new(),
                stake: DEFAULT_STAKE,
                bet: 1000,
                winner_uid: String::new(),
                results: Vec::new(),
                settlement: None,
                played_count: 0,
                turn_deadline_ms: None,
                turn_token: 0,
                game_token: format!("sam-{}-{}", thread_id, now_ms()),
                previous_winner_uid: previous_winner_uid.to_string(),
                created_at_ms: now_ms(),
                start_countdown_at_ms: None,
                start_countdown_by: String::new(),
                lobby_deadline_ms: None,
                lobby_token: 0,
                escrow: RoomEscrow::default(),
            };
            self.save(room.clone());
            Ok(room)
        }

        /// Hẹn hủy sảnh chờ sau 5 phút (JS `scheduleLobbyCleanup` khi mở
        /// bàn). Handler gọi ngay sau `create` và giữ vé trong effect
        /// `ScheduleLobby`; timer hết hạn gọi `expire_lobby` với vé này.
        /// Gọi lại sẽ cấp vé mới (vé cũ tự vô hiệu).
        pub fn schedule_lobby_timeout(&mut self, thread_id: &str) -> Option<SamLobbyTicket> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned()?;
            if room.status != RoomStatus::Waiting {
                return None;
            }
            room.lobby_token += 1;
            let deadline = now_ms().saturating_add(LOBBY_TIMEOUT_MS);
            room.lobby_deadline_ms = Some(deadline);
            let ticket = SamLobbyTicket { deadline_ms: deadline, token: room.lobby_token };
            self.save(room);
            Some(ticket)
        }

        /// Hủy sảnh chờ đã hết hạn: chỉ khi bàn vẫn đang chờ, chưa đếm
        /// ngược, vé khớp (token + hạn) và đã quá hạn. Trả bàn đã xóa
        /// để handler báo vào nhóm; `None` = vé cũ/bàn đã bắt đầu chơi
        /// (timer thừa tự vô hiệu, không bắn nhầm).
        pub fn expire_lobby(&mut self, thread_id: &str, ticket: SamLobbyTicket, now: u64) -> Option<SamRoom> {
            let room = self.rooms_by_thread.get(thread_id).cloned()?;
            if room.status != RoomStatus::Waiting
                || room.start_countdown_at_ms.is_some()
                || room.lobby_deadline_ms != Some(ticket.deadline_ms)
                || room.lobby_token != ticket.token
                || now < ticket.deadline_ms
            {
                return None;
            }
            self.remove(thread_id);
            Some(room)
        }

        /// Bắt đầu đếm ngược 10s (JS `startRoom`: đặt `startCountdownAt`
        /// rồi mới chia bài khi hết giờ). Mã lỗi: NO_GAME / NOT_WAITING /
        /// NOT_OWNER / NEED_TWO_PLAYERS / COUNTING_DOWN (đã đếm ngược).
        /// Bắt đầu đếm ngược thì sảnh chờ hết hiệu lực (vé lobby cũ vô
        /// hiệu — ván sắp chia bài, không hủy nữa).
        pub fn begin_countdown(&mut self, thread_id: &str, uid: &str) -> Result<SamRoom, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if room.start_countdown_at_ms.is_some() {
                return Err("COUNTING_DOWN");
            }
            if room.players.len() < MIN_PLAYERS {
                return Err("NEED_TWO_PLAYERS");
            }
            room.start_countdown_at_ms = Some(now_ms().saturating_add(START_COUNTDOWN_MS));
            room.start_countdown_by = uid.to_string();
            room.lobby_deadline_ms = None;
            room.lobby_token += 1;
            self.save(room.clone());
            Ok(room)
        }

        /// Hết 10s đếm ngược: kiểm tra vé (deadline phải đúng hạn đã hẹn
        /// — timer cũ/bàn đã hủy tự vô hiệu), xóa trạng thái đếm ngược
        /// rồi chia bài như `start`. Mã lỗi: NO_GAME / NOT_COUNTING_DOWN.
        /// Trả (room, finished_ngay_do_toi_trang) như `start`.
        pub fn complete_countdown(&mut self, thread_id: &str, deadline_ms: u64) -> Result<(SamRoom, bool), &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting || room.start_countdown_at_ms != Some(deadline_ms) {
                return Err("NOT_COUNTING_DOWN");
            }
            let starter = room.start_countdown_by.clone();
            room.start_countdown_at_ms = None;
            room.start_countdown_by = String::new();
            self.save(room);
            self.start(thread_id, &starter)
        }

        /// Vào bàn đang chờ (cùng nhóm). Mã lỗi: NO_GAME / NOT_WAITING /
        /// FULL / ALREADY_JOINED / STARTING (đang đếm ngược 10s — JS
        /// `joinWaiting` trả code `STARTING`, không cho vào giữa chừng).
        pub fn join_waiting(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<(SamRoom, bool), &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.start_countdown_at_ms.is_some() {
                return Err("STARTING");
            }
            if room.is_player(uid) {
                return Ok((room, true));
            }
            if room.players.len() >= MAX_PLAYERS {
                return Err("FULL");
            }
            room.players.push(SamPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), place: 0 });
            self.save(room.clone());
            Ok((room, false))
        }

        /// Vào bàn theo mã 5 chữ số. Mã lỗi: ROOM_NOT_FOUND / WRONG_GROUP /
        /// NOT_WAITING / FULL / ALREADY_JOINED.
        pub fn join(&mut self, thread_id: &str, code: &str, uid: &str, name: &str) -> Result<(SamRoom, bool), &'static str> {
            if !code.chars().all(|c| c.is_ascii_digit()) || code.len() != 5 {
                return Err("ROOM_NOT_FOUND");
            }
            let room = self.get_by_code(code).ok_or("ROOM_NOT_FOUND")?;
            if room.thread_id != thread_id {
                return Err("WRONG_GROUP");
            }
            self.join_waiting(thread_id, uid, name)
        }

        /// Đổi cược khi bàn đang chờ (chủ bàn). 100..=1_000_000.
        pub fn set_bet(&mut self, thread_id: &str, uid: &str, amount: i64) -> Result<SamRoom, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if !(100..=1_000_000).contains(&amount) {
                return Err("INVALID_BET");
            }
            room.stake = amount;
            self.save(room.clone());
            Ok(room)
        }

        /// Chia bài và bắt đầu. Mã lỗi: NO_GAME / NOT_WAITING /
        /// NOT_OWNER / NEED_TWO_PLAYERS.
        /// Trả (room, finished_ngay_do_toi_trang).
        pub fn start(&mut self, thread_id: &str, uid: &str) -> Result<(SamRoom, bool), &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if room.players.len() < MIN_PLAYERS {
                return Err("NEED_TWO_PLAYERS");
            }
            let deck = shuffle_deck(create_deck());
            let n = room.players.len();
            let mut hands: HashMap<String, Vec<Card>> = HashMap::new();
            for (i, p) in room.players.iter().enumerate() {
                let mut hand = Vec::with_capacity(HAND_SIZE);
                for k in 0..HAND_SIZE {
                    hand.push(deck[i + k * n]);
                }
                hands.insert(p.uid.clone(), sort_hand_sam(hand));
            }
            // Tới trắng: tay mạnh nhất thắng ngay.
            let mut best: Option<(String, String)> = None;
            for p in &room.players {
                let hand = hands.get(&p.uid).cloned().unwrap_or_default();
                if let Some(kind) = detect_white_hand(&hand) {
                    let better = match &best {
                        None => true,
                        Some((buid, bkind)) => {
                            let bhand = hands.get(buid).cloned().unwrap_or_default();
                            compare_white_hands(&hand, kind, &bhand, bkind) > 0
                        }
                    };
                    if better {
                        best = Some((p.uid.clone(), kind.to_string()));
                    }
                }
            }
            room.hands = hands;
            room.status = RoomStatus::Playing;
            room.played_count = 0;
            if let Some((winner, kind)) = best {
                room.white_hand = Some((winner.clone(), kind));
                room.winner_uid = winner.clone();
                let finished = finish_room(&mut room, &winner, "white-hand");
                self.save(room.clone());
                let _ = finished;
                return Ok((room, true));
            }
            let first = if !room.previous_winner_uid.is_empty()
                && room.players.iter().any(|p| p.uid == room.previous_winner_uid)
            {
                room.previous_winner_uid.clone()
            } else {
                let idx = rand::thread_rng().gen_range(0..n);
                room.players[idx].uid.clone()
            };
            room.turn_uid = first;
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok((room, false))
        }

        fn next_turn(room: &mut SamRoom, after_uid: &str) {
            let n = room.players.len();
            let idx = room.players.iter().position(|p| p.uid == after_uid).unwrap_or(0);
            for step in 1..=n {
                let cand = &room.players[(idx + step) % n];
                if room.hands.get(&cand.uid).map(|h| !h.is_empty()).unwrap_or(false)
                    && !room.passed.contains(&cand.uid)
                {
                    room.turn_uid = cand.uid.clone();
                    return;
                }
            }
        }

        /// Đánh bài. Mã lỗi: NO_GAME / NOT_PLAYER / NOT_TURN /
        /// ALREADY_PASSED / INVALID_* (parse) / INVALID_COMBINATION /
        /// CANNOT_BEAT / CARD_NOT_IN_HAND / CANNOT_FINISH_WITH_TWO /
        /// CANNOT_LEAVE_TWO_LAST.
        pub fn play(&mut self, thread_id: &str, uid: &str, input: &str) -> Result<PlayOutcome, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing {
                return Err("NO_GAME");
            }
            if !room.is_player(uid) {
                return Err("NOT_PLAYER");
            }
            if room.turn_uid != uid {
                return Err("NOT_TURN");
            }
            if room.passed.contains(uid) {
                return Err("ALREADY_PASSED");
            }
            let hand = room.hands.get(uid).cloned().unwrap_or_default();
            let cards = parse_play_text(&hand, input)?;
            let validation = validate_play(&hand, cards, room.current_combo.as_ref());
            if !validation.ok {
                return Err(match validation.code {
                    "CANNOT_BEAT" => "CANNOT_BEAT",
                    "CARD_NOT_IN_HAND" => "CARD_NOT_IN_HAND",
                    "INVALID_COMBINATION" => "INVALID_COMBINATION",
                    _ => "INVALID_COMBINATION",
                });
            }
            let combo = validation.combo.ok_or("INVALID_COMBINATION")?;
            // Không được để lá 2 làm lá cuối / kết thúc bằng 2.
            let remaining = hand.len() - combo.cards.len();
            if remaining == 0 && combo.cards.iter().any(|c| c.rank == 15) {
                return Err("CANNOT_FINISH_WITH_TWO");
            }
            if remaining == 1 {
                let last = remove_cards(&hand, &combo.cards);
                if last.iter().any(|c| c.rank == 15) {
                    return Err("CANNOT_LEAVE_TWO_LAST");
                }
            }
            // Báo 1 lá: nếu có người khác còn 1 lá mà mình giữ lại lá
            // lớn hơn lá vừa đánh → ghi vi phạm, phạt khi người đó về nhất.
            let max_played = combo.cards.iter().map(|c| c.rank).max().unwrap_or(0);
            let max_held = hand.iter().map(|c| c.rank).max().unwrap_or(0);
            if max_held > max_played {
                for p in room.players.clone() {
                    if p.uid != uid && room.hand_count(&p.uid) == 1 {
                        let total_left: usize = room.players.iter().map(|q| room.hand_count(&q.uid)).sum();
                        room.bao_one_violations.push(Transfer {
                            from: uid.to_string(),
                            to: p.uid.clone(),
                            amount: total_left as i64 * room.stake,
                            reason: "bao-one-penalty".to_string(),
                        });
                    }
                }
            }
            // Chặt 2 bằng tứ quý (và chặt chồng tứ quý).
            let mut sam_lung = false;
            if let Some(current) = &room.current_combo {
                if combo.kind == ComboKind::FourKind && current.kind == ComboKind::Single && current.main_rank == 15 {
                    room.chop_events.push(Transfer {
                        from: room.last_play_uid.clone(),
                        to: uid.to_string(),
                        amount: CHOP_BET_MULTIPLIER * room.stake,
                        reason: "chop-four-kind".to_string(),
                    });
                } else if combo.kind == ComboKind::FourKind && current.kind == ComboKind::FourKind {
                    room.chop_events.push(Transfer {
                        from: room.last_play_uid.clone(),
                        to: uid.to_string(),
                        amount: CHOP_BET_MULTIPLIER * room.stake,
                        reason: "chop-four-kind".to_string(),
                    });
                }
            }
            // Báo Sâm bị chặn → lủng.
            if room.sam_status == SamStatus::Called && room.sam_caller_uid != uid {
                room.sam_status = SamStatus::Failed;
                room.sam_blocked_by_uid = uid.to_string();
                sam_lung = true;
            }
            if room.sam_caller_uid == uid {
                room.sam_caller_played = true;
            }
            room.hands.insert(uid.to_string(), remove_cards(&hand, &combo.cards));
            *room.played_by_uid.entry(uid.to_string()).or_insert(0) += 1;
            room.played_count += 1;
            room.last_play_uid = uid.to_string();
            room.last_play = Some(combo.clone());
            room.current_combo = Some(combo.clone());
            // Người vừa đánh hết bài → thắng ngay.
            if room.hand_count(uid) == 0 {
                room.winner_uid = uid.to_string();
                finish_room(&mut room, uid, "normal");
                self.save(room.clone());
                return Ok(PlayOutcome { room, combo, sam_lung, finished: true });
            }
            // Hết vòng: mọi người còn lại đều đã bỏ lượt → người đánh
            // cuối mở vòng mới.
            let active: Vec<String> = room
                .players
                .iter()
                .filter(|p| room.hand_count(&p.uid) > 0)
                .map(|p| p.uid.clone())
                .collect();
            let others_passed = active.iter().all(|u| u == uid || room.passed.contains(u));
            if others_passed {
                room.passed.clear();
                room.current_combo = None;
                room.turn_uid = uid.to_string();
            } else {
                Self::next_turn(&mut room, uid);
            }
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok(PlayOutcome { room, combo, sam_lung, finished: false })
        }

        /// Bỏ lượt. Mã lỗi: NO_GAME / NOT_PLAYER / NOT_TURN /
        /// CANNOT_PASS_ON_LEAD / MUST_PLAY_HIGHEST_CARD.
        pub fn pass(&mut self, thread_id: &str, uid: &str) -> Result<PassOutcome, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing {
                return Err("NO_GAME");
            }
            if !room.is_player(uid) {
                return Err("NOT_PLAYER");
            }
            if room.turn_uid != uid {
                return Err("NOT_TURN");
            }
            if room.current_combo.is_none() {
                return Err("CANNOT_PASS_ON_LEAD");
            }
            if room.passed.contains(uid) {
                return Err("ALREADY_PASSED");
            }
            // Báo 1 lá: nếu có người còn 1 lá và mình có lá chặn được
            // thì không được bỏ lượt.
            let hand = room.hands.get(uid).cloned().unwrap_or_default();
            let one_card = room.players.iter().any(|p| p.uid != uid && room.hand_count(&p.uid) == 1);
            if one_card {
                let can_beat = hand.iter().any(|c| {
                    validate_play(&hand, vec![*c], room.current_combo.as_ref()).ok
                });
                if can_beat {
                    return Err("MUST_PLAY_HIGHEST_CARD");
                }
            }
            room.passed.insert(uid.to_string());
            let active: Vec<String> = room
                .players
                .iter()
                .filter(|p| room.hand_count(&p.uid) > 0)
                .map(|p| p.uid.clone())
                .collect();
            let round_cleared = active.iter().all(|u| room.passed.contains(u));
            if round_cleared {
                room.passed.clear();
                room.current_combo = None;
                room.turn_uid = room.last_play_uid.clone();
            } else {
                Self::next_turn(&mut room, uid);
            }
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok(PassOutcome { room, round_cleared })
        }

        /// Báo Sâm (chỉ trước nước bài đầu tiên). Mã lỗi: NO_GAME /
        /// NOT_PLAYER / TOO_LATE.
        pub fn call_sam(&mut self, thread_id: &str, uid: &str) -> Result<SamRoom, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing {
                return Err("NO_GAME");
            }
            if !room.is_player(uid) {
                return Err("NOT_PLAYER");
            }
            if room.played_count > 0 || room.sam_status != SamStatus::None {
                return Err("TOO_LATE");
            }
            room.sam_status = SamStatus::Called;
            room.sam_caller_uid = uid.to_string();
            room.sam_caller_played = false;
            room.turn_uid = uid.to_string();
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok(room)
        }

        /// Hết 60 giây lượt: nếu đang cầm cái thì bot tự đánh lá lẻ
        /// nhỏ nhất, còn không thì tự bỏ lượt.
        pub fn timeout_turn(&mut self, thread_id: &str, uid: &str) -> Result<TimeoutOutcome, &'static str> {
            let room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing || room.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let hand = room.hands.get(uid).cloned().unwrap_or_default();
            if room.current_combo.is_none() {
                // Cầm cái: đánh lá lẻ nhỏ nhất (trừ 2 nếu còn lá khác).
                let mut card = hand.iter().min_by_key(|c| c.rank).copied();
                if card.is_some_and(|c| c.rank == 15) && hand.len() > 1 {
                    card = hand.iter().filter(|c| c.rank != 15).min_by_key(|c| c.rank).copied();
                }
                let Some(card) = card else { return Err("NO_GAME") };
                let input = card.code();
                drop(room);
                match self.play(thread_id, uid, &input) {
                    Ok(out) => Ok(TimeoutOutcome { room: out.room, action: "play", combo: Some(out.combo), finished: out.finished }),
                    Err(_) => self.force_pass(thread_id, uid),
                }
            } else {
                // Có bộ trên bàn: tìm nước chặn rẻ nhất, không thì bỏ lượt.
                let best = cheapest_beating(&hand, room.current_combo.as_ref());
                if let Some(cards) = best {
                    let input = cards.iter().map(|c| c.code()).collect::<Vec<_>>().join(" ");
                    drop(room);
                    match self.play(thread_id, uid, &input) {
                        Ok(out) => Ok(TimeoutOutcome { room: out.room, action: "play", combo: Some(out.combo), finished: out.finished }),
                        Err(_) => self.force_pass(thread_id, uid),
                    }
                } else {
                    self.force_pass(thread_id, uid)
                }
            }
        }

        fn force_pass(&mut self, thread_id: &str, uid: &str) -> Result<TimeoutOutcome, &'static str> {
            match self.pass(thread_id, uid) {
                Ok(out) => Ok(TimeoutOutcome { room: out.room, action: "pass", combo: None, finished: false }),
                Err(code) => Err(code),
            }
        }

        /// Rời bàn. Chờ: rời danh sách (chủ rời → hủy bàn). Đang chơi:
        /// người rời bị loại; còn 1 người thì người đó thắng.
        pub fn leave(&mut self, thread_id: &str, uid: &str) -> Result<LeaveOutcome, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            match room.status {
                RoomStatus::Waiting => {
                    let idx = room.players.iter().position(|p| p.uid == uid).ok_or("NOT_PLAYER")?;
                    room.players.remove(idx);
                    room.hands.remove(uid);
                    if room.players.is_empty() || room.owner_id == uid {
                        self.remove(thread_id);
                        return Ok(LeaveOutcome { room, cancelled: true, finished: false });
                    }
                    self.save(room.clone());
                    Ok(LeaveOutcome { room, cancelled: false, finished: false })
                }
                RoomStatus::Playing => {
                    if !room.is_player(uid) {
                        return Err("NOT_PLAYER");
                    }
                    room.hands.insert(uid.to_string(), Vec::new());
                    room.passed.insert(uid.to_string());
                    let remaining: Vec<String> = room
                        .players
                        .iter()
                        .filter(|p| room.hand_count(&p.uid) > 0)
                        .map(|p| p.uid.clone())
                        .collect();
                    if remaining.len() == 1 {
                        let winner = remaining[0].clone();
                        room.winner_uid = winner.clone();
                        finish_room(&mut room, &winner, "leave");
                        self.save(room.clone());
                        return Ok(LeaveOutcome { room, cancelled: false, finished: true });
                    }
                    if room.turn_uid == uid {
                        Self::next_turn(&mut room, uid);
                        room.turn_token += 1;
                        room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
                    }
                    self.save(room.clone());
                    Ok(LeaveOutcome { room, cancelled: false, finished: false })
                }
                RoomStatus::Finished => Err("NO_GAME"),
            }
        }

        /// Hủy bàn (chủ bàn). Mã lỗi: NO_GAME / NOT_OWNER.
        pub fn stop(&mut self, thread_id: &str, uid: &str) -> Result<SamRoom, &'static str> {
            let room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            self.remove(thread_id);
            Ok(room)
        }

        /// Tính sổ quyết toán cho room đã kết thúc (xem `calculate_settlement`).
        pub fn settlement(&self, room: &SamRoom) -> Option<Settlement> {
            room.settlement.clone()
        }
    }

    /// Nước chặn rẻ nhất (dùng cho timeout tự đánh): thử mọi tập con
    /// của tay bài (tối đa 10 lá → 1023 tập), chọn bộ ít lá nhất rồi
    /// số nhỏ nhất.
    pub fn cheapest_beating(hand: &[Card], current: Option<&Combo>) -> Option<Vec<Card>> {
        let n = hand.len();
        if n == 0 || n > 13 {
            return None;
        }
        let mut best: Option<(usize, u8, Vec<Card>)> = None;
        for mask in 1..(1usize << n) {
            let cards: Vec<Card> = hand
                .iter()
                .enumerate()
                .filter_map(|(i, c)| if mask & (1 << i) != 0 { Some(*c) } else { None })
                .collect();
            let v = validate_play(hand, cards, current);
            if !v.ok {
                continue;
            }
            let Some(combo) = v.combo else { continue };
            // Không tự đánh 2 làm lá cuối.
            if hand.len() - combo.cards.len() == 0 && combo.cards.iter().any(|c| c.rank == 15) {
                continue;
            }
            let key = (combo.cards.len(), combo.main_rank);
            if best.as_ref().is_none_or(|(bl, br, _)| key < (*bl, *br)) {
                best = Some((combo.cards.len(), combo.main_rank, combo.cards.clone()));
            }
        }
        best.map(|(_, _, cards)| cards)
    }

    /// Sổ quyết toán — port `sam_settlement.rs::calculate_settlement`.
    /// stake mặc định 5000 khi room không đặt (như bản gốc).
    pub fn calculate_settlement(room: &SamRoom) -> Settlement {
        let stake = if room.stake == 0 { 5_000 } else { room.stake.max(1) };
        let winner = room.winner_uid.clone();
        let mut transfers: Vec<Transfer> = Vec::new();
        let add = |transfers: &mut Vec<Transfer>, from: &str, to: &str, amount: i64, reason: &str| {
            if !from.is_empty() && !to.is_empty() && from != to && amount > 0 {
                transfers.push(Transfer { from: from.to_string(), to: to.to_string(), amount, reason: reason.to_string() });
            }
        };
        for chop in &room.chop_events {
            add(&mut transfers, &chop.from, &chop.to, chop.amount, &chop.reason);
        }
        for v in &room.bao_one_violations {
            if v.to == winner {
                add(&mut transfers, &v.from, &v.to, v.amount, "bao-one-penalty");
            }
        }
        let white = room.white_hand.is_some();
        let sam_success = room.sam_status == SamStatus::Success;
        if white || sam_success {
            for p in &room.players {
                if p.uid != winner {
                    add(&mut transfers, &p.uid, &winner, 20 * stake, if white { "white-hand-20x" } else { "bao-sam-success-20x" });
                }
            }
        } else {
            for p in &room.players {
                if p.uid == winner {
                    continue;
                }
                let hand = room.hands.get(&p.uid).cloned().unwrap_or_default();
                let mut counts: HashMap<u8, i64> = HashMap::new();
                for c in &hand {
                    *counts.entry(c.rank).or_insert(0) += 1;
                }
                let played = room.played_by_uid.get(&p.uid).copied().unwrap_or(0);
                let cong = played == 0;
                let mut amount = if cong { 15 * stake } else { 0 };
                for (rank, count) in counts {
                    if rank == 15 {
                        amount += count * 15 * stake;
                        if count == 4 {
                            amount += 15 * stake;
                        }
                    } else if count == 4 {
                        amount += 15 * stake;
                    } else if !cong {
                        amount += count * stake;
                    }
                }
                add(&mut transfers, &p.uid, &winner, amount, "leftover-heo-quad-cong");
            }
            if room.sam_status == SamStatus::Failed && !room.sam_caller_uid.is_empty() && !room.sam_blocked_by_uid.is_empty() {
                let opponents = (room.players.len() as i64 - 1).max(1);
                add(
                    &mut transfers,
                    &room.sam_caller_uid,
                    &room.sam_blocked_by_uid,
                    20 * stake * opponents,
                    "den-sam-20x-per-opponent",
                );
            }
        }
        let mut net: HashMap<String, i64> = HashMap::new();
        for p in &room.players {
            net.insert(p.uid.clone(), 0);
        }
        for t in &transfers {
            *net.entry(t.from.clone()).or_insert(0) -= t.amount;
            *net.entry(t.to.clone()).or_insert(0) += t.amount;
        }
        Settlement { stake, winner_uid: winner, transfers, net }
    }

    /// Kết thúc ván: ghi kết quả + sổ quyết toán (port `finish_room`).
    pub fn finish_room(room: &mut SamRoom, winner_uid: &str, reason: &str) -> Vec<(String, String, u32, usize)> {
        if room.status == RoomStatus::Finished {
            return room.results.clone();
        }
        room.winner_uid = winner_uid.to_string();
        room.status = RoomStatus::Finished;
        room.turn_uid = String::new();
        let mut order = vec![winner_uid.to_string()];
        order.extend(room.players.iter().map(|p| p.uid.clone()).filter(|u| u != winner_uid));
        let mut results = Vec::new();
        for (i, uid) in order.iter().enumerate() {
            let name = room.player_name(uid);
            let left = room.hand_count(uid);
            results.push((uid.clone(), name, (i + 1) as u32, left));
        }
        room.results = results.clone();
        if !room.sam_caller_uid.is_empty() {
            let old = room.sam_status;
            let status = if old == SamStatus::Failed {
                SamStatus::Failed
            } else if winner_uid == room.sam_caller_uid && room.sam_caller_played {
                SamStatus::Success
            } else {
                SamStatus::Failed
            };
            room.sam_status = status;
            if status == SamStatus::Failed && winner_uid != room.sam_caller_uid && room.sam_blocked_by_uid.is_empty() {
                room.sam_blocked_by_uid = winner_uid.to_string();
            }
        }
        let _ = reason;
        room.settlement = Some(calculate_settlement(room));
        results
    }

    /// Caption bàn Sâm (text), theo `roomCaption` trong sam.js.
    pub fn room_caption(room: &SamRoom, notice: &str) -> String {
        // JS `roomCaption` (sam.js): khi đang đếm ngược thì trạng thái
        // là "ĐANG ĐẾM NGƯỢC" + dòng "TRẬN ĐẤU BẮT ĐẦU SAU: X GIÂY".
        let countdown_secs = room.countdown_remaining_secs();
        let mut lines = vec![
            "🃏 SÂM LỐC  •  JOHNTRAN".to_string(),
            format!(
                "Bàn #{}  |  {}",
                room.id,
                if countdown_secs > 0 {
                    "ĐANG ĐẾM NGƯỢC"
                } else {
                    match room.status {
                        RoomStatus::Waiting => "ĐANG CHỜ",
                        RoomStatus::Playing => "ĐANG CHƠI",
                        RoomStatus::Finished => "KẾT THÚC",
                    }
                }
            ),
            format!("Cược: {} xu/người", room.stake),
            format!(
                "Người chơi: {}",
                room.players
                    .iter()
                    .enumerate()
                    .map(|(i, p)| {
                        let turn = if p.uid == room.turn_uid { " ▶" } else { "" };
                        let count = format!("{} lá", room.hand_count(&p.uid));
                        let place = if p.place > 0 { format!(" • hạng {}", p.place) } else { String::new() };
                        format!("{}. {} — {}{}{}", i + 1, p.name, count, place, turn)
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            ),
        ];
        let one_card: Vec<&SamPlayer> =
            room.players.iter().filter(|p| room.hand_count(&p.uid) == 1).collect();
        if !one_card.is_empty() {
            lines.push(String::new());
            lines.push(format!(
                "⚠️ BÁO 1 LÁ: {} chỉ còn 1 lá. Cả bàn cần chú ý chặn.",
                one_card.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")
            ));
        }
        if let Some(last) = &room.last_play {
            lines.push(String::new());
            lines.push(format!("🂠 {} đánh: {}", room.player_name(&room.last_play_uid), format_cards(&last.cards)));
        }
        if room.sam_status == SamStatus::Called {
            lines.push(format!("🔥 {} ĐANG BÁO SÂM", room.player_name(&room.sam_caller_uid)));
        }
        if room.sam_status == SamStatus::Failed {
            lines.push(format!(
                "💥 LỦNG SÂM: {} bị {} chặn!",
                room.player_name(&room.sam_caller_uid),
                room.player_name(&room.sam_blocked_by_uid)
            ));
        }
        if countdown_secs > 0 {
            lines.push(String::new());
            lines.push(format!(
                "⏱️ TRẬN ĐẤU BẮT ĐẦU SAU: {countdown_secs} GIÂY"
            ));
            lines.push(
                "Không thể vào/rời bàn trong thời gian đếm ngược.".to_string(),
            );
        }
        if !notice.is_empty() {
            lines.push(String::new());
            lines.push(notice.to_string());
        }
        if room.status == RoomStatus::Waiting && countdown_secs == 0 {
            lines.push(String::new());
            lines.push(format!("Vào bàn: !sam go hoặc !sam join {}", room.id));
            lines.push("Chủ bàn gõ !sam start khi đủ người.".to_string());
        }
        if room.status == RoomStatus::Playing {
            lines.push(String::new());
            lines.push(format!("Lượt hiện tại: {}", room.player_name(&room.turn_uid)));
            lines.push("Nhập mã lá, chon 1,2, pass hoặc baosam.".to_string());
        }
        lines.join("\n")
    }

    /// Text bài riêng gửi cho từng người chơi (bản JS gửi card canvas;
    /// ở đây gửi text mã lá như fallback của JS).
    pub fn hand_text(room: &SamRoom, uid: &str, turn: bool) -> String {
        let hand = room.hands.get(uid).cloned().unwrap_or_default();
        let codes = hand.iter().map(|c| c.code()).collect::<Vec<_>>().join("  ");
        let names = hand.iter().map(|c| c.name()).collect::<Vec<_>>().join(", ");
        [
            format!("🃏 BÀI SÂM LỐC CỦA BẠN ({} lá)", hand.len()),
            String::new(),
            codes,
            format!("({names})"),
            String::new(),
            if turn { "🎯 ĐẾN LƯỢT BẠN.".to_string() } else { "🔒 Bài này chỉ bạn nhìn thấy.".to_string() },
        ]
        .join("\n")
    }
}

/// Tiến Lên Miền Nam — port từ `plugins/commands/tlmn.js` +
/// `native/game-core-rs/src/tlmn_engine.rs`, `tlmn_parser.rs`,
/// `tlmn_service.rs`.
///
/// Luật: 2–4 người, 13 lá mỗi người. Thứ tự số 2 > A > ... > 3;
/// cùng số thì ♥ > ♦ > ♣ > ♠. Bộ: lẻ, đôi, ba lá, sảnh (không có 2),
/// 3 đôi thông, tứ quý, 4 đôi thông.
/// Chặt: 3 đôi thông chặt 2 và 3 đôi thông nhỏ hơn; tứ quý chặt 2,
/// 3 đôi thông, tứ quý nhỏ hơn; 4 đôi thông chặt 2, đôi 2, 3 đôi thông,
/// tứ quý, 4 đôi thông nhỏ hơn — kể cả khi đã bỏ lượt.
/// Ván đầu người có 3♠ đi trước và phải đánh 3♠; ván sau người thắng
/// trước đi đầu. Người đầu tiên hết bài thắng duy nhất.
/// Thối: rác 1 cược/lá; 2 đen 2, 2 đỏ 4; đôi 2 đen 4, đen&đỏ 6, đỏ 8;
/// 3 đôi thông 6, tứ quý 8, 4 đôi thông 12. Cóng 15 + thối heo/hàng.
/// Tới trắng: sảnh rồng 9x > 6 đôi thông 8x > 4 bộ ba 7x > 2 tứ quý 6x
/// > 12 lá đồng chất 5x > 5 đôi thông 4x > tứ quý 2 3x > 6 đôi 2x.
/// Kết 3♠: đánh 3♠ cuối và thắng → mỗi nhà thua trả 26 cược +
/// heo/hàng thối (không tính rác thường).
/// Chưa port: ví xu (ký quỹ 100×cược, phí nhà 5% cho khoản đặc biệt),
/// luật CỨU LÀNG khi thối 3♠, gửi bài riêng/canvas (text thay thế),
/// đồng bộ store, `pay`/`nap` chuyển xu (cần Users store).
pub mod tlmn {
    use crate::cards::*;
    use crate::escrow::RoomEscrow;
    use crate::now_ms;
    use rand::Rng;
    use std::collections::{HashMap, HashSet};

    pub const MIN_PLAYERS: usize = 2;
    pub const MAX_PLAYERS: usize = 4;
    pub const HAND_SIZE: usize = 13;
    pub const DEFAULT_BET: i64 = 5_000;
    pub const MIN_BET: i64 = 1_000;
    pub const MAX_BET: i64 = 10_000_000;
    pub const TURN_TIMEOUT_MS: u64 = 60_000;
    /// Đếm ngược khi chủ phòng bấm start (JS `START_COUNTDOWN_MS`, tlmn.js:42).
    pub const START_COUNTDOWN_MS: u64 = 10_000;
    /// Sảnh chờ tự hủy sau 60 giây không đủ người (JS `LOBBY_TIMEOUT_MS`,
    /// `tlmnService.js:19-20` — `scheduleLobbyCleanup` khi mở bàn).
    pub const LOBBY_TIMEOUT_MS: u64 = 60_000;
    pub const AI_UID_PREFIX: &str = "tlmn-ai:";

    pub fn is_ai_uid(uid: &str) -> bool {
        uid.starts_with(AI_UID_PREFIX)
    }

    pub fn parse_card_code(value: &str) -> Option<Card> {
        let source = value.trim().to_ascii_lowercase();
        let (rank_text, suit_text) = if let Some(rest) = source.strip_prefix("10") {
            ("10", rest)
        } else {
            let mut chars = source.chars();
            let rank = chars.next()?;
            let rest: String = chars.collect();
            if !matches!(rank, '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
                return None;
            }
            return build_card(&rank.to_string(), &rest);
        };
        build_card(rank_text, suit_text)
    }

    fn build_card(rank_text: &str, suit_text: &str) -> Option<Card> {
        let rank = match rank_text {
            "j" => 11,
            "q" => 12,
            "k" => 13,
            "a" => 14,
            "2" => 15,
            _ => rank_text.parse::<u8>().ok()?,
        };
        let suit = match suit_text {
            "t" | "dt" => Suit::Clubs,
            "b" | "ch" | "r" | "c" => Suit::from_code(suit_text)?,
            _ => return None,
        };
        Card::new(rank, suit)
    }

    pub fn analyze_combo(input: Vec<Card>) -> Option<Combo> {
        let cards = sort_hand_tlmn(input);
        if cards.is_empty() || cards.iter().any(|c| !(3..=15).contains(&c.rank)) {
            return None;
        }
        let mut counts: Vec<(u8, usize)> = Vec::new();
        for card in &cards {
            if let Some((_, n)) = counts.iter_mut().find(|(r, _)| *r == card.rank) {
                *n += 1;
            } else {
                counts.push((card.rank, 1));
            }
        }
        counts.sort_by_key(|(r, _)| *r);
        let ranks: Vec<u8> = counts.iter().map(|(r, _)| *r).collect();
        let rank_counts: Vec<usize> = counts.iter().map(|(_, n)| *n).collect();
        let top = *cards.last()?;
        let mut kind = None;
        let mut main_rank = top.rank;
        let mut length = cards.len();
        if cards.len() == 1 {
            kind = Some(ComboKind::Single);
        } else if cards.len() == 2 && counts.len() == 1 && rank_counts[0] == 2 {
            kind = Some(ComboKind::Pair);
        } else if cards.len() == 3 && counts.len() == 1 && rank_counts[0] == 3 {
            kind = Some(ComboKind::Triple);
        } else if cards.len() == 4 && counts.len() == 1 && rank_counts[0] == 4 {
            kind = Some(ComboKind::FourKind);
        } else if cards.len() >= 3
            && ranks.len() == cards.len()
            && !ranks.contains(&15)
            && ranks.iter().enumerate().all(|(i, r)| i == 0 || *r == ranks[i - 1] + 1)
        {
            kind = Some(ComboKind::Straight);
            main_rank = *ranks.last()?;
        } else if (6..=8).contains(&cards.len())
            && cards.len() % 2 == 0
            && ranks.len() == cards.len() / 2
            && rank_counts.iter().all(|n| *n == 2)
            && ranks.iter().enumerate().all(|(i, r)| *r != 15 && (i == 0 || *r == ranks[i - 1] + 1))
        {
            kind = Some(ComboKind::PairRun);
            main_rank = *ranks.last()?;
            length = ranks.len();
        }
        let kind = kind?;
        Some(Combo {
            kind,
            length,
            main_rank,
            high_suit: top.suit.tlmn_weight(),
            cards,
        })
    }

    pub fn can_beat(candidate: &Combo, current: Option<&Combo>) -> bool {
        let Some(current) = current else { return true };
        if candidate.kind == current.kind && candidate.length == current.length {
            return candidate.main_rank > current.main_rank
                || (candidate.main_rank == current.main_rank && candidate.high_suit > current.high_suit);
        }
        let target_single_two = current.kind == ComboKind::Single && current.main_rank == 15;
        let target_pair_two = current.kind == ComboKind::Pair && current.main_rank == 15;
        if candidate.kind == ComboKind::PairRun
            && candidate.length == 3
            && (target_single_two || (current.kind == ComboKind::PairRun && current.length == 3))
        {
            return true;
        }
        if candidate.kind == ComboKind::FourKind
            && (target_single_two || (current.kind == ComboKind::PairRun && current.length == 3))
        {
            return true;
        }
        if candidate.kind == ComboKind::PairRun
            && candidate.length >= 4
            && (target_single_two
                || target_pair_two
                || current.kind == ComboKind::FourKind
                || (current.kind == ComboKind::PairRun && current.length >= 3))
        {
            return true;
        }
        false
    }

    /// Số cược phải trả khi `candidate` chặt `current` (0 = không chặt).
    pub fn chop_units(candidate: &Combo, current: &Combo) -> i64 {
        let two_units = |card: &Card| -> i64 {
            if card.suit == Suit::Hearts || card.suit == Suit::Diamonds { 6 } else { 3 }
        };
        let pair_two_units = |cards: &[Card]| -> i64 {
            let red = cards.iter().filter(|c| c.suit == Suit::Hearts || c.suit == Suit::Diamonds).count();
            match red {
                0 => 6,
                1 => 9,
                _ => 12,
            }
        };
        match candidate.kind {
            ComboKind::PairRun if candidate.length == 3 => {
                if current.kind == ComboKind::Single && current.main_rank == 15 {
                    two_units(&current.cards[0])
                } else if current.kind == ComboKind::PairRun && current.length == 3 {
                    6
                } else {
                    0
                }
            }
            ComboKind::FourKind => {
                if current.kind == ComboKind::Single && current.main_rank == 15 {
                    two_units(&current.cards[0])
                } else if current.kind == ComboKind::PairRun && current.length == 3 {
                    6
                } else {
                    0
                }
            }
            ComboKind::PairRun if candidate.length >= 4 => {
                if current.kind == ComboKind::Single && current.main_rank == 15 {
                    two_units(&current.cards[0])
                } else if current.kind == ComboKind::Pair && current.main_rank == 15 {
                    pair_two_units(&current.cards)
                } else if current.kind == ComboKind::FourKind {
                    8
                } else if current.kind == ComboKind::PairRun && current.length >= 3 {
                    6
                } else {
                    0
                }
            }
            _ => 0,
        }
    }

    #[derive(Debug, Clone)]
    pub struct Validation {
        pub ok: bool,
        pub code: &'static str,
        pub combo: Option<Combo>,
    }

    fn invalid(code: &'static str) -> Validation {
        Validation { ok: false, code, combo: None }
    }

    /// `must_contain_3b`: ván đầu, người có 3♠ phải đánh 3♠.
    /// `passed`: đã bỏ lượt trong vòng — chỉ được chen bằng đôi thông ≥4.
    pub fn validate_play(
        hand: &[Card],
        input: Vec<Card>,
        current: Option<&Combo>,
        must_contain_3b: bool,
        passed: bool,
    ) -> Validation {
        let selected = sort_hand_tlmn(input);
        if selected.is_empty() {
            return invalid("EMPTY_PLAY");
        }
        let mut seen = HashSet::new();
        if selected.iter().any(|c| !seen.insert(c.id())) {
            return invalid("DUPLICATE_CARD");
        }
        let hand_ids: HashSet<String> = hand.iter().map(|c| c.id()).collect();
        if selected.iter().any(|c| !hand_ids.contains(&c.id())) {
            return invalid("CARD_NOT_IN_HAND");
        }
        let Some(combo) = analyze_combo(selected.clone()) else {
            return invalid("INVALID_COMBINATION");
        };
        if must_contain_3b && !selected.iter().any(|c| c.id() == "3b") {
            return invalid("MUST_PLAY_THREE_SPADES");
        }
        if passed && !(combo.kind == ComboKind::PairRun && combo.length >= 4) {
            return invalid("ALREADY_PASSED");
        }
        if let Some(current) = current {
            if !can_beat(&combo, Some(current)) {
                return Validation { ok: false, code: "CANNOT_BEAT", combo: Some(combo) };
            }
        }
        Validation { ok: true, code: "OK", combo: Some(combo) }
    }

    /// Tới trắng, theo thứ tự ưu tiên bản JS.
    pub fn detect_white_hand(hand: &[Card]) -> Option<&'static str> {
        let cards = sort_hand_tlmn(hand.to_vec());
        if cards.len() != HAND_SIZE {
            return None;
        }
        let mut counts: Vec<(u8, usize)> = Vec::new();
        for card in &cards {
            if let Some((_, n)) = counts.iter_mut().find(|(r, _)| *r == card.rank) {
                *n += 1;
            } else {
                counts.push((card.rank, 1));
            }
        }
        counts.sort_by_key(|(r, _)| *r);
        let ranks: Vec<u8> = counts.iter().map(|(r, _)| *r).collect();
        let has_run = |length: usize| -> bool {
            let paired: Vec<u8> = counts
                .iter()
                .filter(|(r, n)| *r != 15 && *n >= 2)
                .map(|(r, _)| *r)
                .collect();
            (0..=paired.len().saturating_sub(length)).any(|i| {
                i + length <= paired.len()
                    && paired[i..i + length]
                        .iter()
                        .enumerate()
                        .all(|(o, r)| o == 0 || *r == paired[i + o - 1] + 1)
            })
        };
        let mut kinds: Vec<&'static str> = Vec::new();
        if (3..=14).all(|r| ranks.contains(&r)) {
            kinds.push("dragonStraight");
        }
        if has_run(6) {
            kinds.push("sixPairRun");
        }
        if counts.iter().filter(|(_, n)| *n >= 3).count() >= 4 {
            kinds.push("fourTriples");
        }
        if counts.iter().filter(|(_, n)| *n == 4).count() >= 2 {
            kinds.push("twoFourKinds");
        }
        if [Suit::Spades, Suit::Clubs, Suit::Diamonds, Suit::Hearts]
            .iter()
            .any(|s| cards.iter().filter(|c| c.suit == *s).count() >= 12)
        {
            kinds.push("twelveSameSuit");
        }
        if has_run(5) {
            kinds.push("fivePairRun");
        }
        if counts.iter().any(|(r, n)| *r == 15 && *n == 4) {
            kinds.push("fourTwos");
        }
        if counts.iter().map(|(_, n)| n / 2).sum::<usize>() >= 6 {
            kinds.push("sixPairs");
        }
        [
            "dragonStraight", "sixPairRun", "fourTriples", "twoFourKinds",
            "twelveSameSuit", "fivePairRun", "fourTwos", "sixPairs",
        ]
        .iter()
        .find(|k| kinds.contains(k))
        .copied()
    }

    pub fn white_hand_multiplier(kind: &str) -> i64 {
        match kind {
            "dragonStraight" => 9,
            "sixPairRun" => 8,
            "fourTriples" => 7,
            "twoFourKinds" => 6,
            "twelveSameSuit" => 5,
            "fivePairRun" => 4,
            "fourTwos" => 3,
            "sixPairs" => 2,
            _ => 0,
        }
    }

    pub fn white_hand_label(kind: &str) -> &'static str {
        match kind {
            "dragonStraight" => "Sảnh rồng",
            "sixPairRun" => "6 đôi thông",
            "fourTriples" => "4 bộ ba",
            "twoFourKinds" => "2 tứ quý",
            "twelveSameSuit" => "12 lá đồng chất",
            "fivePairRun" => "5 đôi thông",
            "fourTwos" => "Tứ quý 2",
            "sixPairs" => "6 đôi",
            _ => "Tới trắng",
        }
    }

    // ── Parse nước đánh ─────────────────────────────────────
    fn normalize_text(value: &str) -> String {
        crate::noitu::strip_diacritics(value).to_lowercase()
    }

    fn parse_rank_sequence(value: &str) -> Vec<u8> {
        let source: String = value
            .chars()
            .filter(|c| !(c.is_whitespace() || matches!(c, ',' | '.' | '_' | '-')))
            .collect();
        let chars: Vec<char> = source.chars().collect();
        let mut result = Vec::new();
        let mut i = 0usize;
        while i < chars.len() {
            let (token, consumed) = if chars[i] == '1' && i + 1 < chars.len() && chars[i + 1] == '0' {
                ("10".to_string(), 2)
            } else {
                (chars[i].to_string(), 1)
            };
            let Some(rank) = crate::cards::parse_rank_token(&token) else { return Vec::new() };
            result.push(rank);
            i += consumed;
        }
        result
    }

    /// Parse text thành các lá bài. Mã lỗi: EMPTY_PLAY / INVALID_SELECTION /
    /// NOT_ENOUGH_CARDS / INVALID_STRAIGHT / UNRECOGNIZED_PLAY /
    /// INVALID_CARD / DUPLICATE_CARD / CARD_NOT_IN_HAND.
    pub fn parse_play_text(hand: &[Card], input: &str) -> Result<Vec<Card>, &'static str> {
        let normalized = normalize_text(input);
        let mut source = normalized.as_str();
        for prefix in ["danh", "play"] {
            if let Some(rest) = source.strip_prefix(prefix) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    source = rest.trim_start();
                    break;
                }
            }
        }
        source = source.trim();
        if source.is_empty() {
            return Err("EMPTY_PLAY");
        }
        // chon 1,2
        for alias in ["chon", "select", "vitri", "vi tri"] {
            if let Some(rest) = source.strip_prefix(alias) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    let tokens: Vec<&str> = rest
                        .split(|c: char| c.is_whitespace() || matches!(c, ',' | ';'))
                        .filter(|t| !t.is_empty())
                        .collect();
                    if tokens.is_empty() {
                        return Err("INVALID_SELECTION");
                    }
                    let sorted = sort_hand_tlmn(hand.to_vec());
                    let mut indexes = Vec::new();
                    for token in tokens {
                        let Ok(n) = token.parse::<usize>() else { return Err("INVALID_SELECTION") };
                        if n < 1 || n > sorted.len() || indexes.contains(&(n - 1)) {
                            return Err("INVALID_SELECTION");
                        }
                        indexes.push(n - 1);
                    }
                    return Ok(sort_hand_tlmn(indexes.into_iter().map(|i| sorted[i]).collect()));
                }
            }
        }
        // doi / sam / tuquy theo số.
        for (aliases, required, exact) in [
            (&["doi", "pair"][..], 2usize, false),
            (&["samco", "sam co", "sam", "triple"][..], 3usize, false),
            (&["tuquy", "tu quy", "four"][..], 4usize, true),
        ] {
            for alias in aliases {
                if let Some(rest) = source.strip_prefix(alias) {
                    if let Some(rank) = parse_rank_token(rest.trim()) {
                        let mut cards: Vec<Card> =
                            sort_hand_tlmn(hand.to_vec()).into_iter().filter(|c| c.rank == rank).collect();
                        let valid = if exact { cards.len() == required } else { cards.len() >= required };
                        if !valid {
                            return Err("NOT_ENOUGH_CARDS");
                        }
                        if !exact {
                            cards = cards.into_iter().rev().take(required).collect();
                        }
                        return Ok(sort_hand_tlmn(cards));
                    }
                }
            }
        }
        // 3dt / 4dt + dãy số: đôi thông.
        for (prefix, len) in [("3dt", 3usize), ("4dt", 4usize)] {
            if let Some(rest) = source.strip_prefix(prefix) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    let ranks = parse_rank_sequence(rest);
                    if ranks.len() != len
                        || ranks.iter().enumerate().any(|(i, r)| i > 0 && *r != ranks[i - 1] + 1)
                        || ranks.contains(&15)
                    {
                        return Err("INVALID_STRAIGHT");
                    }
                    let sorted = sort_hand_tlmn(hand.to_vec());
                    let mut selected = Vec::new();
                    for rank in ranks {
                        let pair: Vec<Card> = sorted.iter().filter(|c| c.rank == rank).copied().collect();
                        if pair.len() < 2 {
                            return Err("NOT_ENOUGH_CARDS");
                        }
                        selected.extend(pair.into_iter().take(2));
                    }
                    return Ok(sort_hand_tlmn(selected));
                }
            }
        }
        // sanh 345 / straight.
        for prefix in ["sanh", "straight"] {
            if let Some(rest) = source.strip_prefix(prefix) {
                if rest.chars().next().is_some_and(|c| c.is_whitespace()) {
                    let ranks = parse_rank_sequence(rest);
                    if ranks.len() < 3
                        || ranks.contains(&15)
                        || ranks.iter().enumerate().any(|(i, r)| i > 0 && *r != ranks[i - 1] + 1)
                    {
                        return Err("INVALID_STRAIGHT");
                    }
                    let sorted = sort_hand_tlmn(hand.to_vec());
                    let mut selected = Vec::new();
                    for rank in ranks {
                        let Some(card) = sorted.iter().rev().find(|c| c.rank == rank) else {
                            return Err("NOT_ENOUGH_CARDS");
                        };
                        selected.push(*card);
                    }
                    return Ok(sort_hand_tlmn(selected));
                }
            }
        }
        // Mã lá trực tiếp.
        let chars: Vec<char> = source.chars().collect();
        let mut i = 0usize;
        let mut cards = Vec::new();
        while i < chars.len() {
            if chars[i].is_whitespace() || matches!(chars[i], ',' | ';' | '.' | '+' | '/' | '|') {
                i += 1;
                continue;
            }
            let rank_token = if chars[i] == '1' && chars.get(i + 1) == Some(&'0') {
                i += 2;
                "10".to_string()
            } else if matches!(chars[i], '3'..='9' | 'j' | 'q' | 'k' | 'a' | '2') {
                let t = chars[i].to_string();
                i += 1;
                t
            } else {
                return Err("UNRECOGNIZED_PLAY");
            };
            let suit_token = if chars.get(i) == Some(&'c') && chars.get(i + 1) == Some(&'h') {
                i += 2;
                "ch".to_string()
            } else if chars.get(i).is_some_and(|c| matches!(c, 'b' | 'r' | 'c' | 't')) {
                let t = chars[i].to_string();
                i += 1;
                t
            } else {
                return Err("UNRECOGNIZED_PLAY");
            };
            let Some(card) = parse_card_code(&format!("{rank_token}{suit_token}")) else {
                return Err("INVALID_CARD");
            };
            cards.push(card);
        }
        if cards.is_empty() {
            return Err("UNRECOGNIZED_PLAY");
        }
        let mut seen = HashSet::new();
        if cards.iter().any(|c| !seen.insert(c.id())) {
            return Err("DUPLICATE_CARD");
        }
        let hand_ids: HashSet<String> = hand.iter().map(|c| c.id()).collect();
        if cards.iter().any(|c| !hand_ids.contains(&c.id())) {
            return Err("CARD_NOT_IN_HAND");
        }
        Ok(sort_hand_tlmn(cards))
    }

    /// AI: thử mọi tập con của tay bài (tối đa 8191 tập), chọn nước
    /// hợp lệ rẻ nhất (`quick` = false) hoặc xả nhiều lá nhất
    /// (`quick` = true, dùng cho goiy/auto). Port `tlmn_choose_ai_move_inner`.
    pub fn choose_ai_move(hand: &[Card], current: Option<&Combo>, passed: bool, quick: bool) -> Option<Combo> {
        if hand.is_empty() || hand.len() > 13 {
            return None;
        }
        let limit = 1usize << hand.len();
        let mut best: Option<Combo> = None;
        let mut best_score = if quick { f64::NEG_INFINITY } else { f64::INFINITY };
        for mask in 1..limit {
            let cards: Vec<Card> = hand
                .iter()
                .enumerate()
                .filter_map(|(i, c)| if mask & (1 << i) != 0 { Some(*c) } else { None })
                .collect();
            let v = validate_play(hand, cards, current, false, passed);
            if !v.ok {
                continue;
            }
            let Some(combo) = v.combo else { continue };
            let n = combo.cards.len() as f64;
            let prio = match combo.kind {
                ComboKind::PairRun => 90.0,
                ComboKind::Straight => 75.0,
                ComboKind::FourKind => 70.0,
                ComboKind::Triple => 45.0,
                ComboKind::Pair => 30.0,
                ComboKind::Single => 10.0,
            };
            let score = if quick {
                n * 1_000.0 + prio * 10.0 - combo.main_rank as f64 * 2.0 - combo.high_suit as f64
            } else {
                let lead = if current.is_some() {
                    0.0
                } else if combo.cards.len() == 1 {
                    0.0
                } else {
                    n * 100.0
                };
                lead + n * 10.0 + combo.main_rank as f64 * 3.0 + combo.high_suit as f64
            };
            let better = if quick { score > best_score } else { score < best_score };
            if better {
                best_score = score;
                best = Some(combo);
            }
        }
        best
    }

    // ── Room / state machine ────────────────────────────────
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum RoomStatus {
        Waiting,
        Playing,
        Finished,
    }

    #[derive(Debug, Clone)]
    pub struct TlmnPlayer {
        pub uid: String,
        pub name: String,
        pub ai: bool,
    }

    #[derive(Debug, Clone)]
    pub struct Transfer {
        pub from: String,
        pub to: String,
        pub amount: i64,
        pub reason: String,
    }

    #[derive(Debug, Clone, Default)]
    pub struct Settlement {
        pub bet: i64,
        pub winner_uid: String,
        pub transfers: Vec<Transfer>,
        pub net: HashMap<String, i64>,
        /// Kết 3♠ thành công (26 cược + heo/hàng, không tính rác).
        pub ket_three_spades: bool,
        pub white_hand: Option<(String, String)>,
    }

    #[derive(Debug, Clone)]
    pub struct TlmnRoom {
        pub id: String,
        pub thread_id: String,
        pub status: RoomStatus,
        pub owner_id: String,
        pub owner_name: String,
        pub players: Vec<TlmnPlayer>,
        pub hands: HashMap<String, Vec<Card>>,
        pub turn_uid: String,
        pub current_combo: Option<Combo>,
        pub last_play_uid: String,
        pub last_play: Option<Combo>,
        pub passed: HashSet<String>,
        pub played_by_uid: HashMap<String, u32>,
        /// Người đã tham gia vòng cuối (dùng cho Kết/Thối 3♠).
        pub chop_events: Vec<Transfer>,
        pub bet: i64,
        pub practice: bool,
        pub winner_uid: String,
        pub results: Vec<(String, String, u32, usize)>,
        pub settlement: Option<Settlement>,
        pub played_count: u32,
        pub first_play_of_game: bool,
        pub turn_deadline_ms: Option<u64>,
        pub turn_token: u64,
        pub game_token: String,
        pub previous_winner_uid: String,
        pub created_at_ms: u64,
        /// Hạn đếm ngược bắt đầu ván (ms epoch) — `Some` khi chủ phòng đã
        /// bấm start và đang đếm ngược 10s (JS `room.startCountdownAt`).
        pub start_countdown_at_ms: Option<u64>,
        /// Người đã bấm start (để `complete_countdown` chia bài đúng chủ phòng).
        pub start_countdown_by: String,
        /// Hạn hủy sảnh chờ (ms epoch) — `Some` từ lúc mở bàn tới khi
        /// bắt đầu đếm ngược; hết hạn mà chưa đủ người thì hủy bàn.
        pub lobby_deadline_ms: Option<u64>,
        /// Token vé sảnh chờ — timer cũ tự vô hiệu khi token/hạn đổi.
        pub lobby_token: u64,
        /// Trạng thái ký quỹ ví (đợt 3): tiền giữ/trả/hoàn theo ván.
        pub escrow: RoomEscrow,
    }

    impl TlmnRoom {
        pub fn hand_count(&self, uid: &str) -> usize {
            self.hands.get(uid).map(|h| h.len()).unwrap_or(0)
        }
        /// Số giây đếm ngược còn lại (làm tròn lên như JS
        /// `Math.ceil((startCountdownAt - Date.now()) / 1000)`); 0 khi
        /// không đếm ngược.
        pub fn countdown_remaining_secs(&self) -> u64 {
            match self.start_countdown_at_ms {
                Some(deadline) => deadline.saturating_sub(now_ms()).div_ceil(1000),
                None => 0,
            }
        }
        pub fn player_name(&self, uid: &str) -> String {
            self.players.iter().find(|p| p.uid == uid).map(|p| p.name.clone()).unwrap_or_else(|| "Người chơi".to_string())
        }
        pub fn is_player(&self, uid: &str) -> bool {
            self.players.iter().any(|p| p.uid == uid)
        }
        pub fn active_uids(&self) -> Vec<String> {
            self.players.iter().filter(|p| self.hand_count(&p.uid) > 0).map(|p| p.uid.clone()).collect()
        }
    }

    #[derive(Debug, Clone)]
    pub struct PlayOutcome {
        pub room: TlmnRoom,
        pub combo: Combo,
        pub chop: Option<Transfer>,
        pub finished: bool,
    }

    #[derive(Debug, Clone)]
    pub struct PassOutcome {
        pub room: TlmnRoom,
        pub round_cleared: bool,
    }

    #[derive(Debug, Clone)]
    pub struct TimeoutOutcome {
        pub room: TlmnRoom,
        pub action: &'static str,
        pub combo: Option<Combo>,
        pub finished: bool,
    }

    #[derive(Debug, Clone)]
    pub struct LeaveOutcome {
        pub room: TlmnRoom,
        pub cancelled: bool,
        pub finished: bool,
    }

    /// Vé hẹn hủy sảnh chờ Tiến Lên — theo mẫu `caro::LobbyTicket`
    /// (không có `generation`; token + hạn là đủ để timer cũ vô hiệu).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct TlmnLobbyTicket {
        pub deadline_ms: u64,
        pub token: u64,
    }

    #[derive(Default)]
    pub struct TlmnStore {
        rooms_by_thread: HashMap<String, TlmnRoom>,
        rooms_by_code: HashMap<String, String>,
    }

    fn room_code_5() -> String {
        use rand::Rng;
        let mut rng = rand::thread_rng();
        (0..5).map(|_| rng.gen_range(0..10).to_string()).collect::<Vec<_>>().join("")
    }

    impl TlmnStore {
        pub fn get(&self, thread_id: &str) -> Option<TlmnRoom> {
            self.rooms_by_thread.get(thread_id).cloned()
        }
        /// Dời deadline lượt hiện tại (dùng cho test timer: hẹn deadline
        /// gần để timer chạy thật mà không phải chờ đủ 60 giây).
        pub fn set_turn_deadline(&mut self, thread_id: &str, deadline_ms: u64) -> bool {
            match self.rooms_by_thread.get_mut(thread_id) {
                Some(room) => {
                    room.turn_deadline_ms = Some(deadline_ms);
                    true
                }
                None => false,
            }
        }
        /// Dời hạn đếm ngược bắt đầu ván (dùng cho test timer: hẹn hạn
        /// gần để timer đếm ngược chạy thật mà không chờ đủ 10 giây).
        pub fn set_countdown_deadline(&mut self, thread_id: &str, deadline_ms: u64) -> bool {
            match self.rooms_by_thread.get_mut(thread_id) {
                Some(room) => {
                    room.start_countdown_at_ms = Some(deadline_ms);
                    true
                }
                None => false,
            }
        }
        /// Dời hạn hủy sảnh chờ (dùng cho test timer: hẹn hạn gần để
        /// timer lobby chạy thật mà không chờ đủ 60 giây).
        pub fn set_lobby_deadline(&mut self, thread_id: &str, deadline_ms: u64) -> bool {
            match self.rooms_by_thread.get_mut(thread_id) {
                Some(room) => {
                    room.lobby_deadline_ms = Some(deadline_ms);
                    true
                }
                None => false,
            }
        }
        pub fn get_by_code(&self, code: &str) -> Option<TlmnRoom> {
            let thread = self.rooms_by_code.get(code)?;
            self.rooms_by_thread.get(thread).cloned()
        }
        pub fn is_busy(&self, thread_id: &str) -> bool {
            self.rooms_by_thread.get(thread_id).is_some_and(|r| r.status != RoomStatus::Finished)
        }
        pub fn remove(&mut self, thread_id: &str) -> bool {
            if let Some(room) = self.rooms_by_thread.remove(thread_id) {
                self.rooms_by_code.remove(&room.id);
                true
            } else {
                false
            }
        }

        /// Ghi đè trạng thái ký quỹ của bàn (handler reserve/refund xong).
        pub fn set_escrow(&mut self, thread_id: &str, escrow: RoomEscrow) -> bool {
            let Some(mut room) = self.rooms_by_thread.get(thread_id).cloned() else {
                return false;
            };
            room.escrow = escrow;
            self.save(room);
            true
        }
        /// Khôi phục bàn đã lưu bền (restore sau restart) — ghi đè bàn RAM
        /// cùng thread (nếu có) rồi trả bàn đã khôi phục.
        pub fn restore(&mut self, room: TlmnRoom) -> TlmnRoom {
            self.save(room.clone());
            room
        }
        fn save(&mut self, room: TlmnRoom) {
            self.rooms_by_code.insert(room.id.clone(), room.thread_id.clone());
            self.rooms_by_thread.insert(room.thread_id.clone(), room);
        }

        fn new_room(&self, thread_id: &str, uid: &str, name: &str, previous_winner_uid: &str, practice: bool) -> TlmnRoom {
            let mut id = room_code_5();
            for _ in 0..20 {
                if !self.rooms_by_code.contains_key(&id) {
                    break;
                }
                id = room_code_5();
            }
            TlmnRoom {
                id,
                thread_id: thread_id.to_string(),
                status: RoomStatus::Waiting,
                owner_id: uid.to_string(),
                owner_name: crate::clean_name(name, "Người chơi"),
                players: vec![TlmnPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), ai: false }],
                hands: HashMap::new(),
                turn_uid: String::new(),
                current_combo: None,
                last_play_uid: String::new(),
                last_play: None,
                passed: HashSet::new(),
                played_by_uid: HashMap::new(),
                chop_events: Vec::new(),
                bet: DEFAULT_BET,
                practice,
                winner_uid: String::new(),
                results: Vec::new(),
                settlement: None,
                played_count: 0,
                first_play_of_game: true,
                turn_deadline_ms: None,
                turn_token: 0,
                game_token: format!("tlmn-{}-{}", thread_id, now_ms()),
                previous_winner_uid: previous_winner_uid.to_string(),
                created_at_ms: now_ms(),
                start_countdown_at_ms: None,
                start_countdown_by: String::new(),
                lobby_deadline_ms: None,
                lobby_token: 0,
                escrow: RoomEscrow::default(),
            }
        }

        /// Hẹn hủy sảnh chờ sau 60 giây (JS `scheduleLobbyCleanup` khi
        /// mở bàn). Handler gọi ngay sau `create` và giữ vé trong effect
        /// `ScheduleLobby`; timer hết hạn gọi `expire_lobby` với vé này.
        pub fn schedule_lobby_timeout(&mut self, thread_id: &str) -> Option<TlmnLobbyTicket> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned()?;
            if room.status != RoomStatus::Waiting {
                return None;
            }
            room.lobby_token += 1;
            let deadline = now_ms().saturating_add(LOBBY_TIMEOUT_MS);
            room.lobby_deadline_ms = Some(deadline);
            let ticket = TlmnLobbyTicket { deadline_ms: deadline, token: room.lobby_token };
            self.save(room);
            Some(ticket)
        }

        /// Hủy sảnh chờ đã hết hạn: chỉ khi bàn vẫn đang chờ, chưa đếm
        /// ngược, vé khớp (token + hạn) và đã quá hạn. Trả bàn đã xóa
        /// để handler báo vào nhóm; `None` = vé cũ/bàn đã bắt đầu chơi.
        pub fn expire_lobby(&mut self, thread_id: &str, ticket: TlmnLobbyTicket, now: u64) -> Option<TlmnRoom> {
            let room = self.rooms_by_thread.get(thread_id).cloned()?;
            if room.status != RoomStatus::Waiting
                || room.start_countdown_at_ms.is_some()
                || room.lobby_deadline_ms != Some(ticket.deadline_ms)
                || room.lobby_token != ticket.token
                || now < ticket.deadline_ms
            {
                return None;
            }
            self.remove(thread_id);
            Some(room)
        }

        /// Bắt đầu đếm ngược 10s (JS `startRoom`). Mã lỗi: NO_GAME /
        /// NOT_WAITING / NOT_OWNER / NEED_TWO_PLAYERS / COUNTING_DOWN.
        /// Bắt đầu đếm ngược thì sảnh chờ hết hiệu lực (vé lobby cũ vô hiệu).
        pub fn begin_countdown(&mut self, thread_id: &str, uid: &str) -> Result<TlmnRoom, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if room.start_countdown_at_ms.is_some() {
                return Err("COUNTING_DOWN");
            }
            if room.players.len() < MIN_PLAYERS {
                return Err("NEED_TWO_PLAYERS");
            }
            room.start_countdown_at_ms = Some(now_ms().saturating_add(START_COUNTDOWN_MS));
            room.start_countdown_by = uid.to_string();
            room.lobby_deadline_ms = None;
            room.lobby_token += 1;
            self.save(room.clone());
            Ok(room)
        }

        /// Hết 10s đếm ngược: kiểm tra vé (deadline phải đúng hạn đã hẹn),
        /// xóa trạng thái đếm ngược rồi chia bài như `start`. Mã lỗi:
        /// NO_GAME / NOT_COUNTING_DOWN. Trả (room, finished) như `start`.
        pub fn complete_countdown(&mut self, thread_id: &str, deadline_ms: u64) -> Result<(TlmnRoom, bool), &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting || room.start_countdown_at_ms != Some(deadline_ms) {
                return Err("NOT_COUNTING_DOWN");
            }
            let starter = room.start_countdown_by.clone();
            room.start_countdown_at_ms = None;
            room.start_countdown_by = String::new();
            self.save(room);
            self.start(thread_id, &starter)
        }

        /// Mở bàn. Mã lỗi: RUNNING.
        pub fn create(&mut self, thread_id: &str, uid: &str, name: &str, previous_winner_uid: &str) -> Result<TlmnRoom, &'static str> {
            if self.is_busy(thread_id) {
                return Err("RUNNING");
            }
            let room = self.new_room(thread_id, uid, name, previous_winner_uid, false);
            self.save(room.clone());
            Ok(room)
        }

        /// Luyện tập với 3 AI (không cược xu). Mã lỗi: RUNNING.
        pub fn create_practice(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<TlmnRoom, &'static str> {
            if self.is_busy(thread_id) {
                return Err("RUNNING");
            }
            let mut room = self.new_room(thread_id, uid, name, "", true);
            room.bet = 0;
            for (i, ai_name) in ["AI An", "AI Bình", "AI Chi"].iter().enumerate() {
                room.players.push(TlmnPlayer { uid: format!("{AI_UID_PREFIX}{}", i + 1), name: ai_name.to_string(), ai: true });
            }
            self.save(room.clone());
            Ok(room)
        }

        pub fn join_waiting(&mut self, thread_id: &str, uid: &str, name: &str) -> Result<(TlmnRoom, bool), &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.start_countdown_at_ms.is_some() {
                return Err("STARTING");
            }
            if room.practice {
                return Err("NOT_WAITING");
            }
            if room.is_player(uid) {
                return Ok((room, true));
            }
            if room.players.len() >= MAX_PLAYERS {
                return Err("FULL");
            }
            room.players.push(TlmnPlayer { uid: uid.to_string(), name: crate::clean_name(name, "Người chơi"), ai: false });
            self.save(room.clone());
            Ok((room, false))
        }

        pub fn join(&mut self, thread_id: &str, code: &str, uid: &str, name: &str) -> Result<(TlmnRoom, bool), &'static str> {
            if !code.chars().all(|c| c.is_ascii_digit()) || code.len() != 5 {
                return Err("ROOM_NOT_FOUND");
            }
            let room = self.get_by_code(code).ok_or("ROOM_NOT_FOUND")?;
            if room.thread_id != thread_id {
                return Err("WRONG_GROUP");
            }
            self.join_waiting(thread_id, uid, name)
        }

        /// Đổi cược khi bàn đang chờ (chủ bàn). 1000..=10_000_000.
        pub fn set_bet(&mut self, thread_id: &str, uid: &str, amount: i64) -> Result<TlmnRoom, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if !(MIN_BET..=MAX_BET).contains(&amount) {
                return Err("INVALID_BET");
            }
            room.bet = amount;
            self.save(room.clone());
            Ok(room)
        }

        /// Chia bài và bắt đầu. Mã lỗi: NO_GAME / NOT_WAITING /
        /// NOT_OWNER / NEED_TWO_PLAYERS.
        pub fn start(&mut self, thread_id: &str, uid: &str) -> Result<(TlmnRoom, bool), &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Waiting {
                return Err("NOT_WAITING");
            }
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            if room.players.len() < MIN_PLAYERS {
                return Err("NEED_TWO_PLAYERS");
            }
            let deck = shuffle_deck(create_deck());
            let n = room.players.len();
            let mut hands: HashMap<String, Vec<Card>> = HashMap::new();
            for (i, p) in room.players.iter().enumerate() {
                let mut hand = Vec::with_capacity(HAND_SIZE);
                for k in 0..HAND_SIZE {
                    hand.push(deck[i + k * n]);
                }
                hands.insert(p.uid.clone(), sort_hand_tlmn(hand));
            }
            // Tới trắng: tay mạnh nhất thắng ngay.
            let mut best: Option<(String, String)> = None;
            for p in &room.players {
                let hand = hands.get(&p.uid).cloned().unwrap_or_default();
                if let Some(kind) = detect_white_hand(&hand) {
                    let better = match &best {
                        None => true,
                        Some((_, bkind)) => white_hand_multiplier(kind) > white_hand_multiplier(bkind),
                    };
                    if better {
                        best = Some((p.uid.clone(), kind.to_string()));
                    }
                }
            }
            room.hands = hands;
            room.status = RoomStatus::Playing;
            room.played_count = 0;
            room.first_play_of_game = true;
            if let Some((winner, _kind)) = best {
                room.winner_uid = winner.clone();
                let finished = finish_room(&mut room, &winner, "white-hand");
                self.save(room.clone());
                let _ = finished;
                return Ok((room, true));
            }
            let first = if !room.previous_winner_uid.is_empty()
                && room.players.iter().any(|p| p.uid == room.previous_winner_uid)
            {
                room.previous_winner_uid.clone()
            } else {
                // Ván đầu: người có 3♠ đi trước.
                room.players
                    .iter()
                    .find(|p| room.hands.get(&p.uid).is_some_and(|h| h.iter().any(|c| c.id() == "3b")))
                    .map(|p| p.uid.clone())
                    .unwrap_or_else(|| {
                        let idx = rand::thread_rng().gen_range(0..n);
                        room.players[idx].uid.clone()
                    })
            };
            room.turn_uid = first;
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok((room, false))
        }

        fn next_turn(room: &mut TlmnRoom, after_uid: &str) {
            let n = room.players.len();
            let idx = room.players.iter().position(|p| p.uid == after_uid).unwrap_or(0);
            for step in 1..=n {
                let cand = &room.players[(idx + step) % n];
                if room.hand_count(&cand.uid) > 0 && !room.passed.contains(&cand.uid) {
                    room.turn_uid = cand.uid.clone();
                    return;
                }
            }
        }

        /// Đánh bài. Mã lỗi: NO_GAME / NOT_PLAYER / NOT_TURN /
        /// ALREADY_PASSED / MUST_PLAY_THREE_SPADES / INVALID_* /
        /// INVALID_COMBINATION / CANNOT_BEAT / CARD_NOT_IN_HAND.
        pub fn play(&mut self, thread_id: &str, uid: &str, input: &str) -> Result<PlayOutcome, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing {
                return Err("NO_GAME");
            }
            if !room.is_player(uid) {
                return Err("NOT_PLAYER");
            }
            if room.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let hand = room.hands.get(uid).cloned().unwrap_or_default();
            let cards = parse_play_text(&hand, input)?;
            let must_3b = room.first_play_of_game && hand.iter().any(|c| c.id() == "3b");
            let passed = room.passed.contains(uid);
            let validation = validate_play(&hand, cards, room.current_combo.as_ref(), must_3b, passed);
            if !validation.ok {
                return Err(match validation.code {
                    "CANNOT_BEAT" => "CANNOT_BEAT",
                    "CARD_NOT_IN_HAND" => "CARD_NOT_IN_HAND",
                    "INVALID_COMBINATION" => "INVALID_COMBINATION",
                    "MUST_PLAY_THREE_SPADES" => "MUST_PLAY_THREE_SPADES",
                    "ALREADY_PASSED" => "ALREADY_PASSED",
                    _ => "INVALID_COMBINATION",
                });
            }
            let combo = validation.combo.ok_or("INVALID_COMBINATION")?;
            // Chặt: ghi sự kiện chặt (tính tiền ở settlement).
            let mut chop = None;
            if let Some(current) = &room.current_combo {
                let units = chop_units(&combo, current);
                if units > 0 {
                    let t = Transfer {
                        from: room.last_play_uid.clone(),
                        to: uid.to_string(),
                        amount: units * room.bet,
                        reason: "chop".to_string(),
                    };
                    room.chop_events.push(t.clone());
                    chop = Some(t);
                }
            }
            let ket = combo.kind == ComboKind::Single
                && combo.cards.iter().any(|c| c.id() == "3b")
                && hand.len() - combo.cards.len() == 0;
            room.hands.insert(uid.to_string(), remove_cards(&hand, &combo.cards));
            *room.played_by_uid.entry(uid.to_string()).or_insert(0) += 1;
            room.played_count += 1;
            room.first_play_of_game = false;
            room.last_play_uid = uid.to_string();
            room.last_play = Some(combo.clone());
            room.current_combo = Some(combo.clone());
            if room.hand_count(uid) == 0 {
                room.winner_uid = uid.to_string();
                if ket {
                    // Kết 3♠: lưu cờ để settlement tính 26 cược.
                    room.settlement = Some(Settlement {
                        bet: room.bet,
                        winner_uid: uid.to_string(),
                        transfers: Vec::new(),
                        net: HashMap::new(),
                        ket_three_spades: true,
                        white_hand: None,
                    });
                }
                finish_room(&mut room, uid, "normal");
                self.save(room.clone());
                return Ok(PlayOutcome { room, combo, chop, finished: true });
            }
            let active = room.active_uids();
            let others_passed = active.iter().all(|u| u == uid || room.passed.contains(u));
            if others_passed {
                room.passed.clear();
                room.current_combo = None;
                room.turn_uid = uid.to_string();
            } else {
                Self::next_turn(&mut room, uid);
            }
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok(PlayOutcome { room, combo, chop, finished: false })
        }

        /// Bỏ lượt. Mã lỗi: NO_GAME / NOT_PLAYER / NOT_TURN /
        /// CANNOT_PASS_ON_LEAD.
        pub fn pass(&mut self, thread_id: &str, uid: &str) -> Result<PassOutcome, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing {
                return Err("NO_GAME");
            }
            if !room.is_player(uid) {
                return Err("NOT_PLAYER");
            }
            if room.turn_uid != uid {
                return Err("NOT_TURN");
            }
            if room.current_combo.is_none() {
                return Err("CANNOT_PASS_ON_LEAD");
            }
            room.passed.insert(uid.to_string());
            let active = room.active_uids();
            let round_cleared = active.iter().all(|u| room.passed.contains(u));
            if round_cleared {
                room.passed.clear();
                room.current_combo = None;
                room.turn_uid = room.last_play_uid.clone();
            } else {
                Self::next_turn(&mut room, uid);
            }
            room.turn_token += 1;
            room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
            self.save(room.clone());
            Ok(PassOutcome { room, round_cleared })
        }

        /// Hết 60 giây lượt: tự đánh nước rẻ nhất, không thì bỏ lượt.
        pub fn timeout_turn(&mut self, thread_id: &str, uid: &str) -> Result<TimeoutOutcome, &'static str> {
            let room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.status != RoomStatus::Playing || room.turn_uid != uid {
                return Err("NOT_TURN");
            }
            let hand = room.hands.get(uid).cloned().unwrap_or_default();
            let must_3b = room.first_play_of_game && hand.iter().any(|c| c.id() == "3b");
            let passed = room.passed.contains(uid);
            if let Some(combo) = choose_ai_move(&hand, room.current_combo.clone().as_ref(), passed, false) {
                // Nước đầu ván phải có 3♠: AI rẻ nhất có thể không chứa 3♠.
                if must_3b && !combo.cards.iter().any(|c| c.id() == "3b") {
                    let input = "3b";
                    return match self.play(thread_id, uid, input) {
                        Ok(out) => Ok(TimeoutOutcome { room: out.room, action: "play", combo: Some(out.combo), finished: out.finished }),
                        Err(_) => self.force_pass(thread_id, uid),
                    };
                }
                let input = combo.cards.iter().map(|c| c.code()).collect::<Vec<_>>().join(" ");
                return match self.play(thread_id, uid, &input) {
                    Ok(out) => Ok(TimeoutOutcome { room: out.room, action: "play", combo: Some(out.combo), finished: out.finished }),
                    Err(_) => self.force_pass(thread_id, uid),
                };
            }
            self.force_pass(thread_id, uid)
        }

        fn force_pass(&mut self, thread_id: &str, uid: &str) -> Result<TimeoutOutcome, &'static str> {
            match self.pass(thread_id, uid) {
                Ok(out) => Ok(TimeoutOutcome { room: out.room, action: "pass", combo: None, finished: false }),
                Err(code) => Err(code),
            }
        }

        /// Gợi ý nước đánh nhanh (goiy) / auto: nước xả nhiều lá nhất.
        pub fn hint_move(&self, thread_id: &str, uid: &str) -> Option<Combo> {
            let room = self.rooms_by_thread.get(thread_id)?;
            if room.status != RoomStatus::Playing || room.turn_uid != uid {
                return None;
            }
            let hand = room.hands.get(uid).cloned().unwrap_or_default();
            choose_ai_move(&hand, room.current_combo.clone().as_ref(), room.passed.contains(uid), true)
        }

        /// AI luyện tập đánh một nước (practice). Trả None nếu không
        /// phải lượt AI hoặc ván đã kết thúc.
        pub fn ai_take_turn(&mut self, thread_id: &str) -> Option<TimeoutOutcome> {
            let room = self.rooms_by_thread.get(thread_id).cloned()?;
            if !room.practice || room.status != RoomStatus::Playing {
                return None;
            }
            let uid = room.turn_uid.clone();
            if !is_ai_uid(&uid) {
                return None;
            }
            self.timeout_turn(thread_id, &uid).ok()
        }

        /// Rời bàn. Chờ: rời danh sách (chủ rời → hủy bàn). Đang chơi:
        /// người rời bị loại; còn 1 người thì người đó thắng.
        pub fn leave(&mut self, thread_id: &str, uid: &str) -> Result<LeaveOutcome, &'static str> {
            let mut room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            match room.status {
                RoomStatus::Waiting => {
                    let idx = room.players.iter().position(|p| p.uid == uid).ok_or("NOT_PLAYER")?;
                    room.players.remove(idx);
                    room.hands.remove(uid);
                    if room.players.is_empty() || room.owner_id == uid {
                        self.remove(thread_id);
                        return Ok(LeaveOutcome { room, cancelled: true, finished: false });
                    }
                    self.save(room.clone());
                    Ok(LeaveOutcome { room, cancelled: false, finished: false })
                }
                RoomStatus::Playing => {
                    if !room.is_player(uid) {
                        return Err("NOT_PLAYER");
                    }
                    room.hands.insert(uid.to_string(), Vec::new());
                    room.passed.insert(uid.to_string());
                    let remaining = room.active_uids();
                    if remaining.len() == 1 {
                        let winner = remaining[0].clone();
                        room.winner_uid = winner.clone();
                        finish_room(&mut room, &winner, "leave");
                        self.save(room.clone());
                        return Ok(LeaveOutcome { room, cancelled: false, finished: true });
                    }
                    if room.turn_uid == uid {
                        Self::next_turn(&mut room, uid);
                        room.turn_token += 1;
                        room.turn_deadline_ms = Some(now_ms() + TURN_TIMEOUT_MS);
                    }
                    self.save(room.clone());
                    Ok(LeaveOutcome { room, cancelled: false, finished: false })
                }
                RoomStatus::Finished => Err("NO_GAME"),
            }
        }

        /// Hủy bàn (chủ bàn). Mã lỗi: NO_GAME / NOT_OWNER.
        pub fn stop(&mut self, thread_id: &str, uid: &str) -> Result<TlmnRoom, &'static str> {
            let room = self.rooms_by_thread.get(thread_id).cloned().ok_or("NO_GAME")?;
            if room.owner_id != uid {
                return Err("NOT_OWNER");
            }
            self.remove(thread_id);
            Ok(room)
        }
    }

    /// Tiền thối còn trên tay (đơn vị cược), theo bảng trong tlmn.js.
    /// `include_ordinary`: có tính rác thường 1/lá không (Kết 3♠ thì không).
    pub fn leftover_penalty(hand: &[Card], bet: i64, include_ordinary: bool) -> i64 {
        let mut counts: HashMap<u8, usize> = HashMap::new();
        for c in hand {
            *counts.entry(c.rank).or_insert(0) += 1;
        }
        let mut amount: i64 = 0;
        // Đôi 2.
        if let Some(&n) = counts.get(&15) {
            if n == 2 {
                let red = hand.iter().filter(|c| c.rank == 15 && (c.suit == Suit::Hearts || c.suit == Suit::Diamonds)).count();
                amount += match red {
                    0 => 4,
                    1 => 6,
                    _ => 8,
                } * bet;
            } else {
                // 2 lẻ: đen 2, đỏ 4.
                for c in hand.iter().filter(|c| c.rank == 15) {
                    amount += if c.suit == Suit::Hearts || c.suit == Suit::Diamonds { 4 } else { 2 } * bet;
                }
            }
        }
        // Hàng thối: 3 đôi thông / tứ quý / 4 đôi thông (tính theo bộ
        // lớn nhất còn trên tay — xấp xỉ: mỗi bộ đủ điều kiện tính 1 lần).
        let ranks: Vec<u8> = counts.keys().copied().collect();
        let mut pair_ranks: Vec<u8> = counts.iter().filter(|(_, n)| **n >= 2).map(|(r, _)| *r).collect();
        pair_ranks.sort_unstable();
        let mut has_4run = false;
        let mut has_3run = false;
        for w in pair_ranks.windows(4) {
            if w.iter().enumerate().all(|(i, r)| i == 0 || *r == w[i - 1] + 1) && !w.contains(&15) {
                has_4run = true;
            }
        }
        for w in pair_ranks.windows(3) {
            if w.iter().enumerate().all(|(i, r)| i == 0 || *r == w[i - 1] + 1) && !w.contains(&15) {
                has_3run = true;
            }
        }
        if has_4run {
            amount += 12 * bet;
        } else if has_3run {
            amount += 6 * bet;
        }
        if counts.values().any(|n| *n == 4) {
            amount += 8 * bet;
        }
        let _ = ranks;
        if include_ordinary {
            // Rác thường: mỗi lá không thuộc heo/hàng tính 1 cược.
            // (Đơn giản hóa: đếm lá 3–A không nằm trong đôi thông/tứ quý
            //  đã tính — ở đây tính mọi lá thường còn lại.)
            let special: usize = counts.get(&15).copied().unwrap_or(0)
                + if has_4run { 8 } else if has_3run { 6 } else { 0 }
                + counts.values().filter(|n| **n == 4).map(|n| *n).sum::<usize>();
            let ordinary = hand.len().saturating_sub(special);
            amount += ordinary as i64 * bet;
        }
        amount
    }

    /// Sổ quyết toán TLMN (port rút gọn `tlmn_service::calculate_settlement`):
    /// thối + chặt + tới trắng (hệ số × cược) + Kết 3♠ (26 cược).
    /// Phí nhà 5% cho khoản đặc biệt CHƯA áp dụng (xem doc module).
    pub fn calculate_settlement(room: &TlmnRoom) -> Settlement {
        let bet = room.bet.max(1);
        let winner = room.winner_uid.clone();
        let mut transfers: Vec<Transfer> = Vec::new();
        let add = |transfers: &mut Vec<Transfer>, from: &str, to: &str, amount: i64, reason: &str| {
            if !from.is_empty() && !to.is_empty() && from != to && amount > 0 {
                transfers.push(Transfer { from: from.to_string(), to: to.to_string(), amount, reason: reason.to_string() });
            }
        };
        for chop in &room.chop_events {
            add(&mut transfers, &chop.from, &chop.to, chop.amount, "chop");
        }
        let ket = room.settlement.as_ref().is_some_and(|s| s.ket_three_spades);
        let white = room.settlement.as_ref().and_then(|s| s.white_hand.clone());
        if let Some((_, kind)) = &white {
            let mult = white_hand_multiplier(kind);
            for p in &room.players {
                if p.uid != winner {
                    add(&mut transfers, &p.uid, &winner, mult * bet, "white-hand");
                }
            }
        } else if ket {
            for p in &room.players {
                if p.uid == winner {
                    continue;
                }
                let hand = room.hands.get(&p.uid).cloned().unwrap_or_default();
                let amount = 26 * bet + leftover_penalty(&hand, bet, false);
                add(&mut transfers, &p.uid, &winner, amount, "ket-three-spades");
            }
        } else {
            for p in &room.players {
                if p.uid == winner {
                    continue;
                }
                let hand = room.hands.get(&p.uid).cloned().unwrap_or_default();
                let played = room.played_by_uid.get(&p.uid).copied().unwrap_or(0);
                let cong = played == 0;
                let mut amount = leftover_penalty(&hand, bet, true);
                if cong {
                    amount += 15 * bet;
                }
                add(&mut transfers, &p.uid, &winner, amount, "leftover");
            }
        }
        let mut net: HashMap<String, i64> = HashMap::new();
        for p in &room.players {
            net.insert(p.uid.clone(), 0);
        }
        for t in &transfers {
            *net.entry(t.from.clone()).or_insert(0) -= t.amount;
            *net.entry(t.to.clone()).or_insert(0) += t.amount;
        }
        Settlement {
            bet,
            winner_uid: winner,
            transfers,
            net,
            ket_three_spades: ket,
            white_hand: white,
        }
    }

    /// Kết thúc ván: ghi kết quả + sổ quyết toán.
    pub fn finish_room(room: &mut TlmnRoom, winner_uid: &str, reason: &str) -> Vec<(String, String, u32, usize)> {
        if room.status == RoomStatus::Finished {
            return room.results.clone();
        }
        // Tới trắng: giữ loại đã xác định lúc chia bài (tay người thắng
        // lúc này đã hết bài nên không detect lại được).
        let white = room.settlement.as_ref().and_then(|s| s.white_hand.clone()).or_else(|| {
            room.players.iter().find(|p| p.uid == winner_uid).and_then(|p| {
                room.hands.get(&p.uid).and_then(|h| detect_white_hand(h)).map(|k| (winner_uid.to_string(), k.to_string()))
            })
        });
        room.winner_uid = winner_uid.to_string();
        room.status = RoomStatus::Finished;
        room.turn_uid = String::new();
        let mut order = vec![winner_uid.to_string()];
        order.extend(room.players.iter().map(|p| p.uid.clone()).filter(|u| u != winner_uid));
        let mut results = Vec::new();
        for (i, uid) in order.iter().enumerate() {
            results.push((uid.clone(), room.player_name(uid), (i + 1) as u32, room.hand_count(uid)));
        }
        room.results = results.clone();
        if room.settlement.is_none() {
            room.settlement = Some(Settlement {
                bet: room.bet,
                winner_uid: winner_uid.to_string(),
                transfers: Vec::new(),
                net: HashMap::new(),
                ket_three_spades: false,
                white_hand: white.clone(),
            });
        } else if let Some(s) = &mut room.settlement {
            s.white_hand = white.clone();
        }
        let _ = reason;
        room.settlement = Some(calculate_settlement(room));
        results
    }

    /// Caption bàn TLMN (text), theo `tableCaption` trong tlmn.js.
    pub fn table_caption(room: &TlmnRoom, notice: &str) -> String {
        // JS `tableCaption` (tlmn.js): khi đang đếm ngược thì dòng lượt
        // là "Trận đấu bắt đầu sau X giây..." + dòng khóa vào/rời bàn;
        // dòng "Bàn tự hủy sau 60 giây" chỉ hiện khi đang chờ thường.
        let countdown_secs = room.countdown_remaining_secs();
        let mut lines = vec![
            format!("🃏 BÀN CHƠI TIẾN LÊN MIỀN NAM #{}", room.id),
            String::new(),
            format!("👑 Chủ phòng: {}", room.owner_name),
            if room.practice {
                "🧠 Luyện tập với 3 AI • Không cược xu".to_string()
            } else {
                format!("💰 Mức cược: {} • 📜 Chế độ: Về nhất • các nhà còn lại thua", format_money(room.bet))
            },
            if countdown_secs > 0 {
                format!("⏱️ Trận đấu bắt đầu sau {countdown_secs} giây...")
            } else {
                match room.status {
                    RoomStatus::Waiting => format!("⏳ Đang chờ người chơi tham gia ({}/4 người)...", room.players.len()),
                    RoomStatus::Playing => format!("🎯 Đến lượt: {} (60s)", room.player_name(&room.turn_uid)),
                    RoomStatus::Finished => "🏁 Ván đã kết thúc.".to_string(),
                }
            },
        ];
        if room.status == RoomStatus::Waiting && countdown_secs == 0 {
            lines.push("⏱️ Bàn tự hủy sau 60 giây nếu chưa đủ người.".to_string());
        }
        if countdown_secs > 0 {
            lines.push(
                "⏱️ Chủ phòng đã xác nhận bắt đầu. Không thể vào/rời bàn trong lúc đếm ngược."
                    .to_string(),
            );
        }
        lines.push(String::new());
        for (i, p) in room.players.iter().enumerate() {
            let active = p.uid == room.turn_uid;
            lines.push(format!(
                "{} {}. {} — {} lá",
                if active { "▶" } else { "•" },
                i + 1,
                p.name,
                room.hand_count(&p.uid)
            ));
        }
        lines.push(String::new());
        if let Some(last) = &room.last_play {
            lines.push(format!("🃏 Vừa đánh: {} — {}", room.player_name(&room.last_play_uid), format_cards(&last.cards)));
        } else {
            lines.push("🃏 Chưa có lượt đánh.".to_string());
        }
        if !notice.is_empty() {
            lines.push(notice.to_string());
        }
        if room.status == RoomStatus::Waiting && countdown_secs == 0 {
            lines.push(format!("👉 Nhắn join {} để vào bàn ngay!", room.id));
        } else if room.status == RoomStatus::Waiting {
            // Đang đếm ngược: JS không hiện dòng mời vào bàn nữa.
        } else {
            lines.push("💡 Gửi lá bài trong nhóm để đánh • chon 1,2 chọn theo số trên ảnh • goiy/auto hỗ trợ đánh nhanh • bo để bỏ lượt.".to_string());
        }
        lines.join("\n")
    }

    pub fn format_money(value: i64) -> String {
        let amount = value.max(0);
        if amount >= 1_000_000 && amount % 1_000_000 == 0 {
            format!("{}M$", amount / 1_000_000)
        } else if amount >= 1_000 && amount % 1_000 == 0 {
            format!("{}K$", amount / 1_000)
        } else {
            format!("{}$", crate::format_vi(amount))
        }
    }

    /// Text bài riêng (bản JS gửi card canvas; text này là fallback).
    pub fn hand_text(room: &TlmnRoom, uid: &str, turn: bool) -> String {
        let hand = room.hands.get(uid).cloned().unwrap_or_default();
        let codes = hand.iter().map(|c| c.code()).collect::<Vec<_>>().join("  ");
        let names = hand.iter().map(|c| c.name()).collect::<Vec<_>>().join(", ");
        let player = room.players.iter().find(|p| p.uid == uid);
        [
            format!("🃏 BÀI TRÊN TAY CỦA BẠN ({} lá):", hand.len()),
            format!("👑 {}", player.map(|p| p.name.to_uppercase()).unwrap_or_default()),
            String::new(),
            format!("👉 {codes}"),
            format!("({names})"),
            String::new(),
            if turn {
                "🎯 ĐẾN LƯỢT BẠN — hãy đánh bài hoặc bỏ lượt.".to_string()
            } else {
                "🔒 Chỉ bạn nhìn thấy các lá bài này.".to_string()
            },
            String::new(),
            "♠ Bích (b) • ♣ Chuồn (ch) • ♦ Rô (r) • ♥ Cơ (c)".to_string(),
        ]
        .join("\n")
    }
}

#[cfg(test)]
mod smoke_tests {
    use super::caro;
    use super::noitu;
    use super::sam;
    use super::tlmn;
    use crate::cards::*;

    #[test]
    fn caro_detects_five_in_a_row_and_ai_blocks() {
        let mut board = [None; caro::CELL_COUNT];
        for cell in [1, 2, 3, 4] {
            board[cell - 1] = Some('X');
        }
        assert!(caro::check_winner(&board, 4, 'X'));
        // AI chặn 4 của đối thủ.
        let mut blocking = [None; caro::CELL_COUNT];
        for cell in [50, 51, 52, 53] {
            blocking[cell - 1] = Some('X');
        }
        assert_eq!(caro::choose_ai_move(&blocking, 'O'), Some(49));
        // Không tràn hàng: 15,16,17,18,19 không thắng.
        let mut wrapped = [None; caro::CELL_COUNT];
        for cell in [15, 16, 17, 18, 19] {
            wrapped[cell - 1] = Some('X');
        }
        assert!(!caro::check_winner(&wrapped, 18, 'X'));
    }

    #[test]
    fn caro_solo_flow_ends_on_five() {
        let mut store = caro::CaroStore::default();
        let s = store.start_pvp("t1", "host", "Host", 'X').unwrap();
        assert_eq!(s.status, caro::Status::Waiting);
        let (s, _) = store.join("t1", "guest", "Guest").unwrap();
        assert_eq!(s.turn_symbol, 'X');
        for (uid, cell) in [
            ("host", 1),
            ("guest", 17),
            ("host", 2),
            ("guest", 18),
            ("host", 3),
            ("guest", 19),
            ("host", 4),
            ("guest", 20),
        ] {
            assert!(store.play_move("t1", uid, cell).is_ok());
        }
        let win = store.play_move("t1", "host", 5).unwrap();
        assert!(win.finished && win.winner_symbol == Some('X'));
        assert_eq!(store.play_move("t1", "guest", 21).unwrap_err(), "NO_GAME");
    }

    #[test]
    fn noitu_parses_and_links_phrases() {
        let p = noitu::parse_phrase("ĐIỆN-thoại").unwrap();
        assert_eq!(p.display, "điện thoại");
        assert_eq!(p.first, "dien");
        assert_eq!(p.last, "thoai");
        assert!(noitu::parse_phrase("sinh").is_none());
        assert!(noitu::parse_phrase("một hai ba bốn năm").is_none());

        let mut store = noitu::NoituStore::default();
        let s = store.start("g1", "u1", "A").unwrap();
        store.join("g1", "u2", "B").unwrap();
        // Nước đầu phải bắt đầu bằng tiếng cuối của cụm mở màn.
        let first = s.current.last.clone();
        let wrong = store.play("g1", "u1", "bàn ghế");
        if first != "ban" {
            assert_eq!(wrong.unwrap_err(), "WRONG_LINK");
        }
        let ok = store.play("g1", "u1", &format!("{first} viên"));
        assert!(ok.is_ok(), "nước nối theo tiếng cuối phải hợp lệ: {ok:?}");
        // Tới lượt u2: nối tiếp bằng "viên chức", rồi quay lại tiếng "viên"
        // bằng "chức viên" thì dùng lại "viên chức" sẽ báo DUPLICATE.
        let ok2 = store.play("g1", "u2", "viên chức");
        assert!(ok2.is_ok(), "u2 nối viên chức phải hợp lệ: {ok2:?}");
        let ok3 = store.play("g1", "u1", "chức viên");
        assert!(ok3.is_ok(), "u1 nối chức viên phải hợp lệ: {ok3:?}");
        let dup = store.play("g1", "u2", "viên chức");
        assert_eq!(dup.unwrap_err(), "DUPLICATE");
    }

    #[test]
    fn noitu_solo_bot_replies_or_loses() {
        let mut store = noitu::NoituStore::default();
        let mut s = store.create_solo("g2", "u1", "A").unwrap();
        // Ép từ mở màn về "học sinh" để kiểm tra Bot nối được.
        s.current = noitu::parse_phrase("học sinh").unwrap();
        let reply = noitu::NoituStore::bot_reply(&s);
        assert!(reply.is_some(), "bot phải nối được từ học sinh");
        let reply = reply.unwrap();
        assert_eq!(reply.first, s.current.last);
        assert!(!s.used.contains(&reply.normalized));
        // Mọi từ mở màn trừ "thoại" (hiếm cụm bắt đầu bằng "thoại")
        // đều có cụm nối trong kho; "thoại" thì Bot chịu thua như bản JS
        // khi AI không tìm được cụm (người chơi thắng +5⭐).
        for starter in [
            "học sinh", "bông hoa", "bầu trời", "máy tính", "mặt trời",
            "đường phố", "trường học", "sách vở", "bóng đá",
            "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học",
        ] {
            let mut s2 = s.clone();
            s2.current = noitu::parse_phrase(starter).unwrap();
            assert!(
                noitu::NoituStore::bot_reply(&s2).is_some(),
                "bot phải nối được từ mở màn {starter}"
            );
        }
    }

    #[test]
    fn noitu_quick_scores_and_penalizes() {
        let mut store = noitu::QuickStore::default();
        let s = store.start("g3", "u1", "A").unwrap();
        let now = crate::now_ms();
        let first = s.current.last.clone();
        let ok = store.submit("g3", "u1", &format!("{first} viên"), now).unwrap();
        assert!(ok.ok && ok.score == 1);
        let bad = store.submit("g3", "u1", "bàn ghế", now).unwrap();
        assert!(!bad.ok && bad.code == "WRONG_LINK");
    }

    fn card(rank: u8, suit: Suit) -> Card {
        Card::new(rank, suit).unwrap()
    }

    #[test]
    fn sam_combo_and_white_hand() {
        let pair = sam::analyze_combo(vec![card(3, Suit::Spades), card(3, Suit::Hearts)]).unwrap();
        assert_eq!(pair.kind, ComboKind::Pair);
        let four = sam::analyze_combo(vec![
            card(7, Suit::Spades),
            card(7, Suit::Clubs),
            card(7, Suit::Diamonds),
            card(7, Suit::Hearts),
        ])
        .unwrap();
        let two = sam::analyze_combo(vec![card(15, Suit::Hearts)]).unwrap();
        assert!(sam::can_beat(&four, Some(&two)));
        assert!(!sam::can_beat(&pair, Some(&two)));
        // Sảnh rồng 10 lá.
        let dragon: Vec<Card> = (3..=12).map(|r| card(r, Suit::Spades)).collect();
        assert_eq!(sam::detect_white_hand(&dragon), Some("longStraight"));
        // Parse chon/doi/sanh.
        let hand = vec![
            card(3, Suit::Spades),
            card(3, Suit::Hearts),
            card(4, Suit::Spades),
            card(5, Suit::Spades),
            card(6, Suit::Spades),
        ];
        assert_eq!(sam::parse_play_text(&hand, "doi 3").unwrap().len(), 2);
        assert_eq!(sam::parse_play_text(&hand, "sanh 345").unwrap().len(), 3);
        assert_eq!(sam::parse_play_text(&hand, "chon 1").unwrap(), vec![card(3, Suit::Spades)]);
    }

    #[test]
    fn sam_room_flow_and_settlement_zero_sum() {
        let mut store = sam::SamStore::default();
        store.create("t", "p1", "One", "").unwrap();
        store.join_waiting("t", "p2", "Two").unwrap();
        let (room, finished) = store.start("t", "p1").unwrap();
        assert!(!finished);
        assert_eq!(room.hands.get("p1").map(|h| h.len()), Some(10));
        assert_eq!(room.hands.get("p2").map(|h| h.len()), Some(10));
        // Người đi đầu đánh 1 lá hợp lệ (lá nhỏ nhất).
        let first = room.turn_uid.clone();
        let hand = room.hands.get(&first).cloned().unwrap();
        let code = hand[0].code();
        let out = store.play("t", &first, &code).unwrap();
        assert!(!out.finished);
        // Settlement của ván giả lập: tổng net = 0.
        let mut room = store.get("t").unwrap();
        room.winner_uid = "p1".to_string();
        sam::finish_room(&mut room, "p1", "test");
        let s = room.settlement.unwrap();
        assert_eq!(s.net.values().sum::<i64>(), 0);
    }

    #[test]
    fn tlmn_pair_run_chops_two_and_ai_moves() {
        let run3: Vec<Card> = (3..=5)
            .flat_map(|r| vec![card(r, Suit::Spades), card(r, Suit::Hearts)])
            .collect();
        let combo = tlmn::analyze_combo(run3).unwrap();
        assert_eq!(combo.kind, ComboKind::PairRun);
        assert_eq!(combo.length, 3);
        let two = tlmn::analyze_combo(vec![card(15, Suit::Spades)]).unwrap();
        assert!(tlmn::can_beat(&combo, Some(&two)));
        assert!(tlmn::chop_units(&combo, &two) > 0);
        // Sảnh rồng tới trắng.
        let dragon: Vec<Card> = (3..=14).map(|r| card(r, Suit::Spades)).chain(vec![card(15, Suit::Hearts)]).collect();
        assert_eq!(tlmn::detect_white_hand(&dragon), Some("dragonStraight"));
        // AI chọn được nước.
        let hand = vec![
            card(3, Suit::Spades),
            card(3, Suit::Hearts),
            card(5, Suit::Spades),
            card(9, Suit::Hearts),
        ];
        assert!(tlmn::choose_ai_move(&hand, None, false, false).is_some());
    }

    #[test]
    fn tlmn_room_starts_with_three_of_spades_leader() {
        let mut store = tlmn::TlmnStore::default();
        store.create("t", "p1", "One", "").unwrap();
        store.join_waiting("t", "p2", "Two").unwrap();
        let (room, finished) = store.start("t", "p1").unwrap();
        if finished {
            // Tới trắng ngay — ván kết thúc, bỏ qua kiểm tra lượt.
            return;
        }
        // Người đi trước: người có 3♠ nếu 3♠ được chia, còn không thì
        // người được chọn ngẫu nhiên. 2 người × 13 lá = chỉ 26/52 lá
        // được chia nên 3♠ có ~50% không vào tay ai — test cũ assert
        // cứng "leader luôn có 3♠" nên chập chờn 50/50 (đo 10 fail /
        // 20 lần chạy). Store ở đây là local, không phải store toàn
        // cục `games()` — nguyên nhân không phải race giữa các test.
        let leader = room.turn_uid.clone();
        let leader_hand = room.hands.get(&leader).cloned().unwrap();
        if leader_hand.iter().any(|c| c.id() == "3b") {
            // Nhánh 3♠ được chia: người có 3♠ đi trước và phải đánh 3♠.
            assert!(room.hands.get(&leader).is_some_and(|h| h.iter().any(|c| c.id() == "3b")));
            // Đánh không có 3♠ ở nước đầu → bị từ chối.
            let other = leader_hand.iter().find(|c| c.id() != "3b").copied().unwrap();
            assert_eq!(
                store.play("t", &leader, &other.code()).unwrap_err(),
                "MUST_PLAY_THREE_SPADES"
            );
            assert!(store.play("t", &leader, "3b").is_ok());
        } else {
            // Nhánh 3♠ không được chia: không ai có 3♠, người đi trước
            // được đánh bất kỳ lá hợp lệ nào (`must_3b` trong
            // `TlmnStore::play` chỉ bật khi người đánh đang giữ 3♠).
            assert!(!room.hands.values().any(|h| h.iter().any(|c| c.id() == "3b")));
            let first = leader_hand[0];
            assert!(store.play("t", &leader, &first.code()).is_ok());
        }
    }
}
