//! Persist/restore bàn Sâm/TLMN — port JS `persistRoom` / `onLoad` trong
//! `plugins/commands/sam.js` / `tlmn.js` (`Threads.data.sam_room` /
//! `tlmn_room = game.serialize(room)`).
//!
//! `SamRoom`/`TlmnRoom` không derive `Serialize` (định nghĩa trong
//! `lib.rs`, đợt 2 cũng đang sửa cùng struct) nên snapshot làm bằng struct
//! riêng ở đây, chuyển đổi field-by-field. Bài lưu dạng `{rank, suit_code}`
//! (`"3b"`, `"10ch"`…), enum lưu dạng chuỗi. Mọi field đều
//! `#[serde(default)]` để snapshot cũ (thiếu field mới) vẫn đọc được.
//!
//! Snapshot đã có 4 field đếm ngược/sảnh chờ đợt 2 (`start_countdown_at_ms`,
//! `start_countdown_by`, `lobby_deadline_ms`, `lobby_token`) cho cả Sâm
//! và TLMN (thêm lúc tích hợp sau đợt 2). Mọi field đều `#[serde(default)]`
//! nên snapshot v1 (không có 4 field này) vẫn đọc được — bàn khôi phục
//! về trạng thái chờ không đếm ngược, `onLoad` trong `fun.rs` xử lý
//! tiếp (hủy đếm ngược + hoàn cược nếu ký quỹ không khớp).

use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::cards::{Card, Combo, ComboKind, Suit};
use crate::escrow::RoomEscrow;
use crate::sam::{SamRoom, SamStatus};
use crate::tlmn::TlmnRoom;

/// Phiên bản snapshot hiện tại. `from_*` từ chối `v` lớn hơn (fail closed:
/// dữ liệu lạ được giữ nguyên để đối soát tay, không đoán mò).
pub const SNAPSHOT_VERSION: u32 = 1;

// ── Lá bài / combo ──────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct CardSnap {
    #[serde(default)]
    rank: u8,
    #[serde(default)]
    suit: String,
}

fn card_to_snap(card: Card) -> CardSnap {
    CardSnap {
        rank: card.rank,
        suit: card.suit.code().to_string(),
    }
}

fn card_from_snap(snap: &CardSnap) -> Option<Card> {
    let suit = Suit::from_code(&snap.suit)?;
    Card::new(snap.rank, suit)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ComboSnap {
    #[serde(default)]
    kind: String,
    #[serde(default)]
    length: usize,
    #[serde(default)]
    main_rank: u8,
    #[serde(default)]
    high_suit: i32,
    #[serde(default)]
    cards: Vec<CardSnap>,
}

fn combo_kind_to_str(kind: ComboKind) -> &'static str {
    match kind {
        ComboKind::Single => "single",
        ComboKind::Pair => "pair",
        ComboKind::Triple => "triple",
        ComboKind::FourKind => "four",
        ComboKind::Straight => "straight",
        ComboKind::PairRun => "pairrun",
    }
}

fn combo_kind_from_str(s: &str) -> Option<ComboKind> {
    match s {
        "single" => Some(ComboKind::Single),
        "pair" => Some(ComboKind::Pair),
        "triple" => Some(ComboKind::Triple),
        "four" => Some(ComboKind::FourKind),
        "straight" => Some(ComboKind::Straight),
        "pairrun" => Some(ComboKind::PairRun),
        _ => None,
    }
}

fn combo_to_snap(combo: &Combo) -> ComboSnap {
    ComboSnap {
        kind: combo_kind_to_str(combo.kind).to_string(),
        length: combo.length,
        main_rank: combo.main_rank,
        high_suit: combo.high_suit,
        cards: combo.cards.iter().map(|c| card_to_snap(*c)).collect(),
    }
}

fn combo_from_snap(snap: &ComboSnap) -> Option<Combo> {
    let mut cards = Vec::new();
    for c in &snap.cards {
        cards.push(card_from_snap(c)?);
    }
    Some(Combo {
        kind: combo_kind_from_str(&snap.kind)?,
        length: snap.length,
        main_rank: snap.main_rank,
        high_suit: snap.high_suit,
        cards,
    })
}

// ── Dùng chung ──────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct TransferSnap {
    #[serde(default)]
    from: String,
    #[serde(default)]
    to: String,
    #[serde(default)]
    amount: i64,
    #[serde(default)]
    reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SettlementSnap {
    #[serde(default)]
    bet: i64,
    #[serde(default)]
    winner_uid: String,
    #[serde(default)]
    transfers: Vec<TransferSnap>,
    #[serde(default)]
    net: HashMap<String, i64>,
    #[serde(default)]
    ket_three_spades: bool,
    #[serde(default)]
    white_hand: Option<(String, String)>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct ResultSnap {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    place: u32,
    #[serde(default)]
    left: usize,
}

fn room_status_to_str_waiting_playing_finished(status: crate::sam::RoomStatus) -> &'static str {
    match status {
        crate::sam::RoomStatus::Waiting => "waiting",
        crate::sam::RoomStatus::Playing => "playing",
        crate::sam::RoomStatus::Finished => "finished",
    }
}

fn sam_room_status_from_str(s: &str) -> Option<crate::sam::RoomStatus> {
    match s {
        "waiting" => Some(crate::sam::RoomStatus::Waiting),
        "playing" => Some(crate::sam::RoomStatus::Playing),
        "finished" => Some(crate::sam::RoomStatus::Finished),
        _ => None,
    }
}

fn tlmn_status_from_str(s: &str) -> Option<crate::tlmn::RoomStatus> {
    match s {
        "waiting" => Some(crate::tlmn::RoomStatus::Waiting),
        "playing" => Some(crate::tlmn::RoomStatus::Playing),
        "finished" => Some(crate::tlmn::RoomStatus::Finished),
        _ => None,
    }
}

// ── Sâm ─────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SamPlayerSnap {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    place: u32,
}

/// Snapshot bền của 1 bàn Sâm (v1 + 4 field đếm ngược/sảnh chờ đợt 2).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SamRoomSnapshot {
    #[serde(default)]
    v: u32,
    #[serde(default)]
    id: String,
    #[serde(default)]
    thread_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    owner_id: String,
    #[serde(default)]
    owner_name: String,
    #[serde(default)]
    players: Vec<SamPlayerSnap>,
    #[serde(default)]
    hands: HashMap<String, Vec<CardSnap>>,
    #[serde(default)]
    turn_uid: String,
    #[serde(default)]
    current_combo: Option<ComboSnap>,
    #[serde(default)]
    last_play_uid: String,
    #[serde(default)]
    last_play: Option<ComboSnap>,
    #[serde(default)]
    passed: Vec<String>,
    #[serde(default)]
    played_by_uid: HashMap<String, u32>,
    #[serde(default)]
    sam_status: String,
    #[serde(default)]
    sam_caller_uid: String,
    #[serde(default)]
    sam_blocked_by_uid: String,
    #[serde(default)]
    sam_caller_played: bool,
    #[serde(default)]
    white_hand: Option<(String, String)>,
    #[serde(default)]
    chop_events: Vec<TransferSnap>,
    #[serde(default)]
    bao_one_violations: Vec<TransferSnap>,
    #[serde(default)]
    stake: i64,
    #[serde(default)]
    bet: i64,
    #[serde(default)]
    winner_uid: String,
    #[serde(default)]
    results: Vec<ResultSnap>,
    #[serde(default)]
    settlement: Option<SettlementSnap>,
    #[serde(default)]
    played_count: u32,
    #[serde(default)]
    turn_deadline_ms: Option<u64>,
    #[serde(default)]
    turn_token: u64,
    #[serde(default)]
    game_token: String,
    #[serde(default)]
    previous_winner_uid: String,
    #[serde(default)]
    created_at_ms: u64,
    #[serde(default)]
    escrow: RoomEscrow,
    #[serde(default)]
    start_countdown_at_ms: Option<u64>,
    #[serde(default)]
    start_countdown_by: String,
    #[serde(default)]
    lobby_deadline_ms: Option<u64>,
    #[serde(default)]
    lobby_token: u64,
}

fn sam_status_to_str(status: SamStatus) -> &'static str {
    match status {
        SamStatus::None => "none",
        SamStatus::Called => "called",
        SamStatus::Success => "success",
        SamStatus::Failed => "failed",
    }
}

fn sam_call_status_from_str(s: &str) -> Option<SamStatus> {
    match s {
        "none" => Some(SamStatus::None),
        "called" => Some(SamStatus::Called),
        "success" => Some(SamStatus::Success),
        "failed" => Some(SamStatus::Failed),
        _ => None,
    }
}

pub fn sam_to_snapshot(room: &SamRoom) -> SamRoomSnapshot {
    SamRoomSnapshot {
        v: SNAPSHOT_VERSION,
        id: room.id.clone(),
        thread_id: room.thread_id.clone(),
        status: room_status_to_str_waiting_playing_finished(room.status).to_string(),
        owner_id: room.owner_id.clone(),
        owner_name: room.owner_name.clone(),
        players: room
            .players
            .iter()
            .map(|p| SamPlayerSnap {
                uid: p.uid.clone(),
                name: p.name.clone(),
                place: p.place,
            })
            .collect(),
        hands: room
            .hands
            .iter()
            .map(|(uid, hand)| (uid.clone(), hand.iter().map(|c| card_to_snap(*c)).collect()))
            .collect(),
        turn_uid: room.turn_uid.clone(),
        current_combo: room.current_combo.as_ref().map(combo_to_snap),
        last_play_uid: room.last_play_uid.clone(),
        last_play: room.last_play.as_ref().map(combo_to_snap),
        passed: room.passed.iter().cloned().collect(),
        played_by_uid: room.played_by_uid.clone(),
        sam_status: sam_status_to_str(room.sam_status).to_string(),
        sam_caller_uid: room.sam_caller_uid.clone(),
        sam_blocked_by_uid: room.sam_blocked_by_uid.clone(),
        sam_caller_played: room.sam_caller_played,
        white_hand: room.white_hand.clone(),
        chop_events: room
            .chop_events
            .iter()
            .map(|t| TransferSnap {
                from: t.from.clone(),
                to: t.to.clone(),
                amount: t.amount,
                reason: t.reason.clone(),
            })
            .collect(),
        bao_one_violations: room
            .bao_one_violations
            .iter()
            .map(|t| TransferSnap {
                from: t.from.clone(),
                to: t.to.clone(),
                amount: t.amount,
                reason: t.reason.clone(),
            })
            .collect(),
        stake: room.stake,
        bet: room.bet,
        winner_uid: room.winner_uid.clone(),
        results: room
            .results
            .iter()
            .map(|(uid, name, place, left)| ResultSnap {
                uid: uid.clone(),
                name: name.clone(),
                place: *place,
                left: *left,
            })
            .collect(),
        settlement: room.settlement.as_ref().map(|s| SettlementSnap {
            bet: s.stake,
            winner_uid: s.winner_uid.clone(),
            transfers: s
                .transfers
                .iter()
                .map(|t| TransferSnap {
                    from: t.from.clone(),
                    to: t.to.clone(),
                    amount: t.amount,
                    reason: t.reason.clone(),
                })
                .collect(),
            net: s.net.clone(),
            ket_three_spades: false,
            white_hand: None,
        }),
        played_count: room.played_count,
        turn_deadline_ms: room.turn_deadline_ms,
        turn_token: room.turn_token,
        game_token: room.game_token.clone(),
        previous_winner_uid: room.previous_winner_uid.clone(),
        created_at_ms: room.created_at_ms,
        escrow: room.escrow.clone(),
        start_countdown_at_ms: room.start_countdown_at_ms,
        start_countdown_by: room.start_countdown_by.clone(),
        lobby_deadline_ms: room.lobby_deadline_ms,
        lobby_token: room.lobby_token,
    }
}

pub fn sam_from_snapshot(snap: SamRoomSnapshot) -> Option<SamRoom> {
    if snap.v > SNAPSHOT_VERSION {
        return None;
    }
    let mut hands = HashMap::new();
    for (uid, cards) in &snap.hands {
        let mut hand = Vec::new();
        for c in cards {
            hand.push(card_from_snap(c)?);
        }
        hands.insert(uid.clone(), hand);
    }
    let current_combo = match &snap.current_combo {
        Some(c) => Some(combo_from_snap(c)?),
        None => None,
    };
    let last_play = match &snap.last_play {
        Some(c) => Some(combo_from_snap(c)?),
        None => None,
    };
    let settlement = match &snap.settlement {
        Some(s) => Some(crate::sam::Settlement {
            stake: s.bet,
            winner_uid: s.winner_uid.clone(),
            transfers: s
                .transfers
                .iter()
                .map(|t| crate::sam::Transfer {
                    from: t.from.clone(),
                    to: t.to.clone(),
                    amount: t.amount,
                    reason: t.reason.clone(),
                })
                .collect(),
            net: s.net.clone(),
        }),
        None => None,
    };
    Some(SamRoom {
        id: snap.id,
        thread_id: snap.thread_id,
        status: sam_room_status_from_str(&snap.status)?,
        owner_id: snap.owner_id,
        owner_name: snap.owner_name,
        players: snap
            .players
            .into_iter()
            .map(|p| crate::sam::SamPlayer {
                uid: p.uid,
                name: p.name,
                place: p.place,
            })
            .collect(),
        hands,
        turn_uid: snap.turn_uid,
        current_combo,
        last_play_uid: snap.last_play_uid,
        last_play,
        passed: snap.passed.into_iter().collect::<HashSet<_>>(),
        played_by_uid: snap.played_by_uid,
        sam_status: if snap.sam_status.is_empty() {
            SamStatus::None
        } else {
            sam_call_status_from_str(&snap.sam_status)?
        },
        sam_caller_uid: snap.sam_caller_uid,
        sam_blocked_by_uid: snap.sam_blocked_by_uid,
        sam_caller_played: snap.sam_caller_played,
        white_hand: snap.white_hand,
        chop_events: snap
            .chop_events
            .into_iter()
            .map(|t| crate::sam::Transfer {
                from: t.from,
                to: t.to,
                amount: t.amount,
                reason: t.reason.clone(),
            })
            .collect(),
        bao_one_violations: snap
            .bao_one_violations
            .into_iter()
            .map(|t| crate::sam::Transfer {
                from: t.from,
                to: t.to,
                amount: t.amount,
                reason: t.reason.clone(),
            })
            .collect(),
        stake: snap.stake,
        bet: snap.bet,
        winner_uid: snap.winner_uid,
        results: snap
            .results
            .into_iter()
            .map(|r| (r.uid, r.name, r.place, r.left))
            .collect(),
        settlement,
        played_count: snap.played_count,
        turn_deadline_ms: snap.turn_deadline_ms,
        turn_token: snap.turn_token,
        game_token: snap.game_token,
        previous_winner_uid: snap.previous_winner_uid,
        created_at_ms: snap.created_at_ms,
        escrow: snap.escrow,
        start_countdown_at_ms: snap.start_countdown_at_ms,
        start_countdown_by: snap.start_countdown_by,
        lobby_deadline_ms: snap.lobby_deadline_ms,
        lobby_token: snap.lobby_token,
    })
}

/// Serialize bàn Sâm thành JSON (lưu vào `ThreadData.sam_room`).
pub fn sam_to_json(room: &SamRoom) -> serde_json::Value {
    serde_json::to_value(sam_to_snapshot(room)).unwrap_or(serde_json::Value::Null)
}

/// Khôi phục bàn Sâm từ JSON. `None` = dữ liệu hỏng/không đúng phiên bản —
/// caller GIỮ NGUYÊN bản lưu để đối soát, không mở bàn mới đè lên.
pub fn sam_from_json(value: &serde_json::Value) -> Option<SamRoom> {
    let snap: SamRoomSnapshot = serde_json::from_value(value.clone()).ok()?;
    sam_from_snapshot(snap)
}

// ── Tiến Lên ────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct TlmnPlayerSnap {
    #[serde(default)]
    uid: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    ai: bool,
}

/// Snapshot bền của 1 bàn Tiến Lên (v1).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TlmnRoomSnapshot {
    #[serde(default)]
    v: u32,
    #[serde(default)]
    id: String,
    #[serde(default)]
    thread_id: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    owner_id: String,
    #[serde(default)]
    owner_name: String,
    #[serde(default)]
    players: Vec<TlmnPlayerSnap>,
    #[serde(default)]
    hands: HashMap<String, Vec<CardSnap>>,
    #[serde(default)]
    turn_uid: String,
    #[serde(default)]
    current_combo: Option<ComboSnap>,
    #[serde(default)]
    last_play_uid: String,
    #[serde(default)]
    last_play: Option<ComboSnap>,
    #[serde(default)]
    passed: Vec<String>,
    #[serde(default)]
    played_by_uid: HashMap<String, u32>,
    #[serde(default)]
    chop_events: Vec<TransferSnap>,
    #[serde(default)]
    bet: i64,
    #[serde(default)]
    practice: bool,
    #[serde(default)]
    winner_uid: String,
    #[serde(default)]
    results: Vec<ResultSnap>,
    #[serde(default)]
    settlement: Option<SettlementSnap>,
    #[serde(default)]
    played_count: u32,
    #[serde(default)]
    first_play_of_game: bool,
    #[serde(default)]
    turn_deadline_ms: Option<u64>,
    #[serde(default)]
    turn_token: u64,
    #[serde(default)]
    game_token: String,
    #[serde(default)]
    previous_winner_uid: String,
    #[serde(default)]
    created_at_ms: u64,
    #[serde(default)]
    escrow: RoomEscrow,
    #[serde(default)]
    start_countdown_at_ms: Option<u64>,
    #[serde(default)]
    start_countdown_by: String,
    #[serde(default)]
    lobby_deadline_ms: Option<u64>,
    #[serde(default)]
    lobby_token: u64,
}

pub fn tlmn_to_snapshot(room: &TlmnRoom) -> TlmnRoomSnapshot {
    TlmnRoomSnapshot {
        v: SNAPSHOT_VERSION,
        id: room.id.clone(),
        thread_id: room.thread_id.clone(),
        status: match room.status {
            crate::tlmn::RoomStatus::Waiting => "waiting",
            crate::tlmn::RoomStatus::Playing => "playing",
            crate::tlmn::RoomStatus::Finished => "finished",
        }
        .to_string(),
        owner_id: room.owner_id.clone(),
        owner_name: room.owner_name.clone(),
        players: room
            .players
            .iter()
            .map(|p| TlmnPlayerSnap {
                uid: p.uid.clone(),
                name: p.name.clone(),
                ai: p.ai,
            })
            .collect(),
        hands: room
            .hands
            .iter()
            .map(|(uid, hand)| (uid.clone(), hand.iter().map(|c| card_to_snap(*c)).collect()))
            .collect(),
        turn_uid: room.turn_uid.clone(),
        current_combo: room.current_combo.as_ref().map(combo_to_snap),
        last_play_uid: room.last_play_uid.clone(),
        last_play: room.last_play.as_ref().map(combo_to_snap),
        passed: room.passed.iter().cloned().collect(),
        played_by_uid: room.played_by_uid.clone(),
        chop_events: room
            .chop_events
            .iter()
            .map(|t| TransferSnap {
                from: t.from.clone(),
                to: t.to.clone(),
                amount: t.amount,
                reason: t.reason.clone(),
            })
            .collect(),
        bet: room.bet,
        practice: room.practice,
        winner_uid: room.winner_uid.clone(),
        results: room
            .results
            .iter()
            .map(|(uid, name, place, left)| ResultSnap {
                uid: uid.clone(),
                name: name.clone(),
                place: *place,
                left: *left,
            })
            .collect(),
        settlement: room.settlement.as_ref().map(|s| SettlementSnap {
            bet: s.bet,
            winner_uid: s.winner_uid.clone(),
            transfers: s
                .transfers
                .iter()
                .map(|t| TransferSnap {
                    from: t.from.clone(),
                    to: t.to.clone(),
                    amount: t.amount,
                    reason: t.reason.clone(),
                })
                .collect(),
            net: s.net.clone(),
            ket_three_spades: s.ket_three_spades,
            white_hand: s.white_hand.clone(),
        }),
        played_count: room.played_count,
        first_play_of_game: room.first_play_of_game,
        turn_deadline_ms: room.turn_deadline_ms,
        turn_token: room.turn_token,
        game_token: room.game_token.clone(),
        previous_winner_uid: room.previous_winner_uid.clone(),
        created_at_ms: room.created_at_ms,
        escrow: room.escrow.clone(),
        start_countdown_at_ms: room.start_countdown_at_ms,
        start_countdown_by: room.start_countdown_by.clone(),
        lobby_deadline_ms: room.lobby_deadline_ms,
        lobby_token: room.lobby_token,
    }
}

pub fn tlmn_from_snapshot(snap: TlmnRoomSnapshot) -> Option<TlmnRoom> {
    if snap.v > SNAPSHOT_VERSION {
        return None;
    }
    let mut hands = HashMap::new();
    for (uid, cards) in &snap.hands {
        let mut hand = Vec::new();
        for c in cards {
            hand.push(card_from_snap(c)?);
        }
        hands.insert(uid.clone(), hand);
    }
    let current_combo = match &snap.current_combo {
        Some(c) => Some(combo_from_snap(c)?),
        None => None,
    };
    let last_play = match &snap.last_play {
        Some(c) => Some(combo_from_snap(c)?),
        None => None,
    };
    let settlement = match &snap.settlement {
        Some(s) => Some(crate::tlmn::Settlement {
            bet: s.bet,
            winner_uid: s.winner_uid.clone(),
            transfers: s
                .transfers
                .iter()
                .map(|t| crate::tlmn::Transfer {
                    from: t.from.clone(),
                    to: t.to.clone(),
                    amount: t.amount,
                    reason: t.reason.clone(),
                })
                .collect(),
            net: s.net.clone(),
            ket_three_spades: s.ket_three_spades,
            white_hand: s.white_hand.clone(),
        }),
        None => None,
    };
    Some(TlmnRoom {
        id: snap.id,
        thread_id: snap.thread_id,
        status: tlmn_status_from_str(&snap.status)?,
        owner_id: snap.owner_id,
        owner_name: snap.owner_name,
        players: snap
            .players
            .into_iter()
            .map(|p| crate::tlmn::TlmnPlayer {
                uid: p.uid,
                name: p.name,
                ai: p.ai,
            })
            .collect(),
        hands,
        turn_uid: snap.turn_uid,
        current_combo,
        last_play_uid: snap.last_play_uid,
        last_play,
        passed: snap.passed.into_iter().collect::<HashSet<_>>(),
        played_by_uid: snap.played_by_uid,
        chop_events: snap
            .chop_events
            .into_iter()
            .map(|t| crate::tlmn::Transfer {
                from: t.from,
                to: t.to,
                amount: t.amount,
                reason: t.reason.clone(),
            })
            .collect(),
        bet: snap.bet,
        practice: snap.practice,
        winner_uid: snap.winner_uid,
        results: snap
            .results
            .into_iter()
            .map(|r| (r.uid, r.name, r.place, r.left))
            .collect(),
        settlement,
        played_count: snap.played_count,
        first_play_of_game: snap.first_play_of_game,
        turn_deadline_ms: snap.turn_deadline_ms,
        turn_token: snap.turn_token,
        game_token: snap.game_token,
        previous_winner_uid: snap.previous_winner_uid,
        created_at_ms: snap.created_at_ms,
        escrow: snap.escrow,
        start_countdown_at_ms: snap.start_countdown_at_ms,
        start_countdown_by: snap.start_countdown_by,
        lobby_deadline_ms: snap.lobby_deadline_ms,
        lobby_token: snap.lobby_token,
    })
}

/// Serialize bàn Tiến Lên thành JSON (lưu vào `ThreadData.tlmn_room`).
pub fn tlmn_to_json(room: &TlmnRoom) -> serde_json::Value {
    serde_json::to_value(tlmn_to_snapshot(room)).unwrap_or(serde_json::Value::Null)
}

/// Khôi phục bàn Tiến Lên từ JSON. `None` = dữ liệu hỏng/không đúng phiên
/// bản — caller GIỮ NGUYÊN bản lưu để đối soát, không mở bàn mới đè lên.
pub fn tlmn_from_json(value: &serde_json::Value) -> Option<TlmnRoom> {
    let snap: TlmnRoomSnapshot = serde_json::from_value(value.clone()).ok()?;
    tlmn_from_snapshot(snap)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cards::Suit;
    use crate::sam::SamStore;
    use crate::tlmn::TlmnStore;

    fn card(rank: u8, suit: Suit) -> Card {
        Card::new(rank, suit).unwrap()
    }

    fn rich_sam_room() -> SamRoom {
        let mut store = SamStore::default();
        store.create("t1", "u1", "An", "").expect("create sam room");
        store
            .join_waiting("t1", "u2", "Bình")
            .expect("join sam room");
        let mut room = store.get("t1").expect("room back");
        room.hands.insert(
            "u1".to_string(),
            vec![
                card(3, Suit::Spades),
                card(15, Suit::Hearts),
                card(14, Suit::Clubs),
            ],
        );
        room.hands.insert(
            "u2".to_string(),
            vec![card(5, Suit::Diamonds), card(11, Suit::Spades)],
        );
        room.status = crate::sam::RoomStatus::Playing;
        room.turn_uid = "u2".to_string();
        room.turn_deadline_ms = Some(1_800_000_000_000);
        room.turn_token = 3;
        room.game_token = "game-1".to_string();
        room.current_combo = Some(Combo {
            kind: ComboKind::Pair,
            length: 1,
            main_rank: 5,
            high_suit: 2,
            cards: vec![card(5, Suit::Diamonds), card(5, Suit::Spades)],
        });
        room.last_play_uid = "u1".to_string();
        room.sam_status = SamStatus::Called;
        room.sam_caller_uid = "u1".to_string();
        room.white_hand = Some(("u1".to_string(), "straight-dragon".to_string()));
        room.played_by_uid.insert("u1".to_string(), 2);
        room.passed.insert("u2".to_string());
        room.stake = 5_000;
        room.bet = 1_000;
        room.results = vec![
            ("u1".to_string(), "An".to_string(), 1, 0),
            ("u2".to_string(), "Bình".to_string(), 2, 2),
        ];
        let mut net = HashMap::new();
        net.insert("u1".to_string(), 100_000i64);
        net.insert("u2".to_string(), -100_000i64);
        room.settlement = Some(crate::sam::Settlement {
            stake: 5_000,
            winner_uid: "u1".to_string(),
            transfers: vec![crate::sam::Transfer {
                from: "u2".to_string(),
                to: "u1".to_string(),
                amount: 100_000,
                reason: "normal".to_string(),
            }],
            net,
        });
        room
    }

    fn rich_tlmn_room() -> TlmnRoom {
        let mut store = TlmnStore::default();
        store
            .create("t1", "u1", "An", "")
            .expect("create tlmn room");
        store.join_waiting("t1", "u2", "Bình").expect("join tlmn");
        let mut room = store.get("t1").expect("room back");
        room.hands.insert(
            "u1".to_string(),
            vec![card(3, Suit::Spades), card(15, Suit::Hearts)],
        );
        room.hands
            .insert("u2".to_string(), vec![card(7, Suit::Clubs)]);
        room.status = crate::tlmn::RoomStatus::Playing;
        room.turn_uid = "u1".to_string();
        room.turn_deadline_ms = Some(1_800_000_000_100);
        room.turn_token = 7;
        room.game_token = "game-2".to_string();
        room.bet = 10_000;
        room.first_play_of_game = true;
        room.played_count = 4;
        let mut net = HashMap::new();
        net.insert("u1".to_string(), 20_000i64);
        net.insert("u2".to_string(), -20_000i64);
        room.settlement = Some(crate::tlmn::Settlement {
            bet: 10_000,
            winner_uid: "u1".to_string(),
            transfers: vec![],
            net,
            ket_three_spades: true,
            white_hand: None,
        });
        room
    }

    #[test]
    fn sam_luu_khoi_phuc_khong_mat_bai_luot_ket_qua() {
        let room = rich_sam_room();
        let json = sam_to_json(&room);
        let back = sam_from_json(&json).expect("restore sam room");
        // Round-trip không hao: serialize lại phải giống hệt.
        assert_eq!(sam_to_json(&back), json);
        assert_eq!(back.id, room.id);
        assert_eq!(back.hands.get("u1").unwrap().len(), 3);
        assert_eq!(back.hands.get("u1").unwrap()[1], card(15, Suit::Hearts));
        assert_eq!(back.turn_uid, "u2");
        assert_eq!(back.turn_deadline_ms, Some(1_800_000_000_000));
        assert_eq!(back.turn_token, 3);
        assert_eq!(back.game_token, "game-1");
        assert_eq!(back.sam_status, SamStatus::Called);
        assert_eq!(
            back.settlement.as_ref().unwrap().net.get("u1"),
            Some(&100_000)
        );
        assert_eq!(
            back.white_hand,
            Some(("u1".to_string(), "straight-dragon".to_string()))
        );
        assert!(back.passed.contains("u2"));
    }

    #[test]
    fn tlmn_luu_khoi_phuc_khong_mat_bai_luot_ket_qua() {
        let room = rich_tlmn_room();
        let json = tlmn_to_json(&room);
        let back = tlmn_from_json(&json).expect("restore tlmn room");
        assert_eq!(tlmn_to_json(&back), json);
        assert_eq!(back.hands.get("u2").unwrap(), &vec![card(7, Suit::Clubs)]);
        assert_eq!(back.bet, 10_000);
        assert!(back.first_play_of_game);
        assert!(back.settlement.as_ref().unwrap().ket_three_spades);
        assert_eq!(back.turn_token, 7);
    }

    #[test]
    fn du_lieu_hong_thi_tra_none_chu_khong_doan_mo() {
        let room = rich_sam_room();
        let mut json = sam_to_json(&room);
        json["status"] = serde_json::Value::String("bogus".to_string());
        assert!(sam_from_json(&json).is_none());
        let mut json = sam_to_json(&room);
        json["hands"]["u1"][0]["rank"] = serde_json::json!(99);
        assert!(sam_from_json(&json).is_none());
        let mut json = sam_to_json(&room);
        json["v"] = serde_json::json!(99);
        assert!(sam_from_json(&json).is_none());
        assert!(sam_from_json(&serde_json::json!("khong phai object")).is_none());
    }

    #[test]
    fn snapshot_cu_thieu_field_van_doc_duoc() {
        let minimal = serde_json::json!({
            "v": 1,
            "id": "99999",
            "thread_id": "t9",
            "status": "waiting",
            "players": [{"uid": "u1", "name": "An", "place": 0}]
        });
        let back = sam_from_json(&minimal).expect("old snapshot loads");
        assert_eq!(back.id, "99999");
        assert_eq!(back.stake, 0);
        assert!(back.hands.is_empty());
        assert_eq!(back.status, crate::sam::RoomStatus::Waiting);
    }
}
