"use strict";

const crypto = require("node:crypto");
const engine = require("../../../domain/games/engines/samEngine");
const nativeCore = require("../../../../native");

// Keep explicit monkey-patched engine hooks for older tests/integrations.
// The normal production path never calls these JavaScript deal/white-hand routines.
const DEFAULT_ENGINE_HOOKS = Object.freeze({
  dealCards: engine.dealCards,
  detectWhiteHand: engine.detectWhiteHand,
  compareWhiteHands: engine.compareWhiteHands
});
function hasEngineOverrides() {
  return engine.dealCards !== DEFAULT_ENGINE_HOOKS.dealCards ||
    engine.detectWhiteHand !== DEFAULT_ENGINE_HOOKS.detectWhiteHand ||
    engine.compareWhiteHands !== DEFAULT_ENGINE_HOOKS.compareWhiteHands;
}

const MIN_PLAYERS = 2;
const MAX_PLAYERS = 4;
const MOVE_TIMEOUT_MS = 60 * 1000;
const LOBBY_TIMEOUT_MS = 5 * 60 * 1000;
const roomsByThread = new Map();
const roomsByCode = new Map();
const timers = new Map();
const previousWinners = new Map();

function diagnostics() {
  return nativeCore.getSamServiceDiagnostics?.() || { active: false };
}

function invoke(operation, payload = {}) {
  const response = nativeCore.trySamServiceOperation(operation, payload);
  if (!response?.used) {
    const status = diagnostics();
    throw new Error("Rust Sâm service is not available: " +
      (status.lastError || status.loadError || "native manager is inactive"));
  }
  return response.value;
}

function toWireRoom(room) {
  if (!room || typeof room !== "object") return null;
  const wire = {
    ...room,
    passed: room.passed instanceof Set
      ? Array.from(room.passed, String)
      : Array.isArray(room.passed) ? room.passed.map(String) : []
  };
  return JSON.parse(JSON.stringify(wire));
}

function cacheRoom(room) {
  if (!room || typeof room !== "object") return null;
  const key = String(room.threadId || "");
  const code = String(room.id || "");
  if (!key) return null;
  const existing = roomsByThread.get(key);
  if (existing && String(existing.id) !== code) roomsByCode.delete(String(existing.id));
  roomsByThread.set(key, room);
  if (code) roomsByCode.set(code, room);
  return room;
}

function applyRoom(rawRoom, target = null) {
  if (!rawRoom || typeof rawRoom !== "object" || Array.isArray(rawRoom)) return null;
  const key = String(rawRoom.threadId || "");
  if (!key) return null;
  const current = target || roomsByThread.get(key) || null;
  const next = { ...rawRoom };
  const passedValues = Array.isArray(rawRoom.passed) ? rawRoom.passed.map(String) : [];
  if (current) {
    if (current.passed instanceof Set) {
      current.passed.clear();
      for (const uid of passedValues) current.passed.add(uid);
      next.passed = current.passed;
    } else {
      next.passed = new Set(passedValues);
    }

    if (Array.isArray(current.players) && Array.isArray(rawRoom.players)) {
      current.players.splice(0, current.players.length, ...rawRoom.players.map(player => ({ ...player })));
      next.players = current.players;
    }
    Object.assign(current, next);
    return cacheRoom(current);
  }
  next.passed = new Set(passedValues);
  return cacheRoom(next);
}

function applyOperationResult(result, preferredTarget = null) {
  if (!result || typeof result !== "object") return result;
  const raw = result.state && typeof result.state === "object"
    ? result.state
    : result.room && typeof result.room === "object" &&
      result.room.threadId && result.room.players && !Array.isArray(result.room.players[0]?.handCount)
      ? result.room
      : null;
  if (raw) {
    const state = applyRoom(raw, preferredTarget);
    return { ...result, state };
  }
  return result;
}

function get(threadId) {
  const key = String(threadId || "");
  if (!key) return null;
  const cached = roomsByThread.get(key);
  if (cached) return cached;
  const room = invoke("get", { threadId: key });
  return room ? applyRoom(room) : null;
}

function getByCode(code) {
  const key = String(code || "");
  if (!key) return null;
  const cached = roomsByCode.get(key);
  if (cached) return cached;
  const room = invoke("get_by_code", { code: key });
  return room ? applyRoom(room) : null;
}

function isBusy(threadId) {
  const room = get(threadId);
  return Boolean(room && room.status !== "finished" && room.status !== "cancelled");
}

function syncRoom(room) {
  if (!room || typeof room !== "object") return null;
  const key = String(room.threadId || "");
  if (!key) return null;
  const result = invoke("replace", { threadId: key, room: toWireRoom(room) });
  return applyRoom(result?.room || room, room);
}

function snapshot(room) {
  if (!room) return null;
  syncRoom(room);
  return invoke("snapshot", { threadId: String(room.threadId) });
}

function create(threadId, owner, options = {}) {
  const key = String(threadId || "");
  const uid = String(owner?.uid || "");
  if (!key || !uid) return { ok: false, code: "INVALID_INPUT" };
  let id = String(options.id || "");
  const makeCode = () => String(crypto.randomInt(10000, 100000));
  if (!id) {
    do { id = makeCode(); } while (getByCode(id));
  }
  const gameToken = String(options.gameToken || crypto.randomUUID());
  const previousWinnerUid = String(options.previousWinnerUid || previousWinners.get(key) || "");
  const now = Number(options.now) || Date.now();
  const result = invoke("create", {
    threadId: key,
    id,
    gameToken,
    owner: { uid, name: String(owner?.name || "Người chơi") },
    previousWinnerUid,
    stake: Number(options.stake) || 300,
    now
  });
  if (result?.ok && result.state) {
    const state = applyRoom(result.state);
    if (state?.winnerUid) previousWinners.set(key, String(state.winnerUid));
    return { ...result, state };
  }
  return result;
}

function join(threadId, code, player) {
  const key = String(threadId || "");
  const current = get(key);
  if (current) syncRoom(current);
  const result = invoke("join", {
    threadId: key,
    code: String(code || ""),
    player: { uid: String(player?.uid || ""), name: String(player?.name || "Người chơi") }
  });
  return applyOperationResult(result, current);
}

function joinWaiting(threadId, player) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_ROOM" };
  syncRoom(current);
  const result = invoke("join_waiting", {
    threadId: key,
    player: { uid: String(player?.uid || ""), name: String(player?.name || "Người chơi") }
  });
  return applyOperationResult(result, current);
}

function start(threadId, uid, random) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_ROOM" };
  syncRoom(current);

  // Explicit engine overrides are a compatibility/test injection point. Keep
  // them working while all ordinary game starts go through the atomic Rust path.
  if (hasEngineOverrides()) {
    let dealt;
    try {
      dealt = engine.dealCards(
        current.players.map(player => String(player.uid)),
        typeof random === "function" ? random : Math.random
      );
    } catch {
      return { ok: false, code: "INVALID_DEAL" };
    }
    const whiteHands = [];
    for (let index = 0; index < current.players.length; index += 1) {
      const player = current.players[index];
      const playerId = String(player.uid);
      const hand = dealt.hands[playerId] || [];
      const type = engine.detectWhiteHand(hand);
      if (type) whiteHands.push({ index, uid: playerId, type, hand });
    }
    whiteHands.sort((left, right) =>
      engine.compareWhiteHands(left.hand, left.type, right.hand, right.type) ||
      left.index - right.index
    );
    const winningWhiteHand = whiteHands[0]
      ? { uid: whiteHands[0].uid, type: whiteHands[0].type }
      : null;
    const legacyResult = invoke("start", {
      threadId: key,
      uid: String(uid || ""),
      hands: dealt.hands,
      firstPlayerId: dealt.firstPlayerId,
      whiteHandCandidatesProvided: true,
      whiteHandOverride: winningWhiteHand,
      now: Date.now()
    });
    const applied = applyOperationResult(legacyResult, current);
    if (applied?.state?.winnerUid) previousWinners.set(key, String(applied.state.winnerUid));
    return applied;
  }

  const payload = {
    threadId: key,
    uid: String(uid || ""),
    now: Date.now()
  };
  if (typeof random === "function") {
    try {
      payload.randomValues = Array.from({ length: 52 }, () => {
        const sample = Number(random());
        return Number.isFinite(sample) ? sample : 0;
      });
    } catch {
      return { ok: false, code: "INVALID_DEAL" };
    }
  }

  const result = invoke("deal_and_start", payload);
  const applied = applyOperationResult(result, current);
  if (applied?.state?.winnerUid) previousWinners.set(key, String(applied.state.winnerUid));
  return applied;
}

function play(threadId, uid, input) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current || current.status !== "playing") return { ok: false, code: "NO_GAME" };
  syncRoom(current);
  if (current.cancelPending) return { ok: false, code: "CANCEL_PENDING" };
  let selected;
  if (Array.isArray(input)) {
    selected = input;
  } else {
    const parsed = engine.parsePlayText(current.hands?.[String(uid)] || [], input);
    if (!parsed.ok) return parsed;
    selected = parsed.cards;
  }
  const result = invoke("play", {
    threadId: key,
    uid: String(uid || ""),
    cards: selected,
    now: Date.now()
  });
  const applied = applyOperationResult(result, current);
  if (applied?.state?.winnerUid) previousWinners.set(key, String(applied.state.winnerUid));
  return applied;
}

function pass(threadId, uid) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_GAME" };
  syncRoom(current);
  return applyOperationResult(invoke("pass", { threadId: key, uid: String(uid || "") }), current);
}

function callSam(threadId, uid) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_GAME" };
  syncRoom(current);
  return applyOperationResult(invoke("call_sam", { threadId: key, uid: String(uid || "") }), current);
}

function timeoutTurn(threadId, uid, expected = null) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_TURN" };
  syncRoom(current);
  const payload = {
    threadId: key,
    uid: String(uid || ""),
    now: Date.now()
  };
  if (expected && typeof expected === "object") {
    payload.expectedRoomId = String(expected.roomId || "");
    payload.expectedGameToken = String(expected.gameToken || "");
    payload.expectedTurnVersion = Number(expected.turnVersion);
    payload.expectedPlayedCount = Number(expected.playedCount);
  }
  const result = invoke("timeout_turn", payload);
  const applied = applyOperationResult(result, current);
  if (applied?.state?.winnerUid) previousWinners.set(key, String(applied.state.winnerUid));
  return applied;
}

function leave(threadId, uid) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_GAME" };
  syncRoom(current);
  const result = applyOperationResult(invoke("leave", {
    threadId: key,
    uid: String(uid || ""),
    now: Date.now()
  }), current);
  if (result?.cancelled || result?.state?.status === "finished") clearTimer(key);
  if (result?.state?.winnerUid) previousWinners.set(key, String(result.state.winnerUid));
  return result;
}

function stop(threadId, uid) {
  const key = String(threadId || "");
  const current = get(key);
  if (!current) return { ok: false, code: "NO_ROOM" };
  syncRoom(current);
  const result = applyOperationResult(invoke("stop", {
    threadId: key,
    uid: String(uid || "")
  }), current);
  if (result?.ok) clearTimer(key);
  return result;
}

function finish(room, winnerUid, reason = "normal") {
  const target = typeof room === "object" && room
    ? room
    : get(room);
  if (!target) return [];
  syncRoom(target);
  const result = applyOperationResult(invoke("finish", {
    threadId: String(target.threadId),
    winnerUid: String(winnerUid || ""),
    reason: String(reason || "normal"),
    now: Date.now()
  }), target);
  clearTimer(target.threadId);
  if (result?.state?.winnerUid) previousWinners.set(String(target.threadId), String(result.state.winnerUid));
  return result?.state?.results || result?.results || [];
}

function calculateSettlement(room) {
  if (!room || !Array.isArray(room.players) || !room.hands) return null;
  const result = nativeCore.trySamCalculateSettlement(toWireRoom(room), Date.now());
  if (result?.used) return result.value;
  throw new Error("Rust Sâm settlement is not available: " +
    (nativeCore.getSamSettlementDiagnostics?.().lastError || "native export is inactive"));
}

function serialize(roomOrThreadId) {
  const room = typeof roomOrThreadId === "object" && roomOrThreadId
    ? roomOrThreadId
    : get(roomOrThreadId);
  if (!room) return null;
  syncRoom(room);
  return invoke("serialize", { threadId: String(room.threadId) });
}

function restore(saved) {
  if (!saved || typeof saved !== "object") return null;
  const key = String(saved.threadId || "");
  if (!key) return null;
  const result = invoke("restore", { threadId: key, room: toWireRoom(saved) });
  if (!result) return null;
  const room = applyRoom(result);
  if (room?.winnerUid) previousWinners.set(key, String(room.winnerUid));
  return room;
}

function removeRoom(threadId) {
  const key = String(threadId || "");
  clearTimer(key);
  const room = roomsByThread.get(key);
  const removed = Boolean(invoke("remove", { threadId: key }));
  roomsByThread.delete(key);
  if (room) roomsByCode.delete(String(room.id));
  return removed;
}

function clearTimer(threadId) {
  const key = String(threadId || "");
  const timer = timers.get(key);
  if (timer) clearTimeout(timer);
  timers.delete(key);
}

function watchTurn(threadId, callback, timeoutMs = MOVE_TIMEOUT_MS) {
  const key = String(threadId || "");
  clearTimer(key);
  const cached = get(key);
  if (!cached || cached.status !== "playing" || !cached.turnUid) return false;
  syncRoom(cached);
  // Read the authoritative Rust snapshot after syncing compatibility-only room metadata.
  const room = applyRoom(invoke("get", { threadId: key }), cached) || cached;
  if (room.status !== "playing" || !room.turnUid) return false;
  const uid = String(room.turnUid);
  const playedCount = Number(room.playedCount) || 0;
  const turnVersion = Number(room._turnVersion) || 0;
  const roomId = String(room.id || "");
  const gameToken = String(room.gameToken || "");
  const timer = setTimeout(() => {
    if (timers.get(key) !== timer) return;
    timers.delete(key);
    const validated = invoke("validate_turn_timeout", {
      threadId: key,
      expectedTurnUid: uid,
      expectedRoomId: roomId,
      expectedGameToken: gameToken,
      expectedTurnVersion: turnVersion,
      expectedPlayedCount: playedCount
    });
    if (!validated) return;
    const current = applyRoom(validated, room);
    if (!current) return;
    Promise.resolve(callback?.({
      room: current, uid, turnVersion, roomId, gameToken, playedCount
    })).catch(() => {});
  }, Math.max(0, Number(timeoutMs) || MOVE_TIMEOUT_MS));
  timer.unref?.();
  timers.set(key, timer);
  return true;
}

function watchLobby(threadId, callback, timeoutMs = LOBBY_TIMEOUT_MS) {
  const key = String(threadId || "");
  clearTimer(key);
  const cached = get(key);
  if (!cached || cached.status !== "waiting") return false;
  syncRoom(cached);
  // The Rust room token is authoritative even when the JS compatibility map is stale.
  const room = applyRoom(invoke("get", { threadId: key }), cached) || cached;
  if (room.status !== "waiting") return false;
  const roomId = String(room.id || "");
  const gameToken = String(room.gameToken || "");
  const createdAt = Number(room.createdAt) || 0;
  const timer = setTimeout(() => {
    if (timers.get(key) !== timer) return;
    timers.delete(key);
    const validated = invoke("validate_lobby_timeout", {
      threadId: key,
      expectedRoomId: roomId,
      expectedGameToken: gameToken,
      expectedCreatedAt: createdAt
    });
    if (!validated) return;
    const current = applyRoom(validated, room);
    if (!current) return;
    Promise.resolve(callback?.({ room: current, roomId, gameToken, createdAt })).catch(() => {});
  }, Math.max(0, Number(timeoutMs) || LOBBY_TIMEOUT_MS));
  timer.unref?.();
  timers.set(key, timer);
  return true;
}

module.exports = {
  MIN_PLAYERS,
  MAX_PLAYERS,
  MOVE_TIMEOUT_MS,
  LOBBY_TIMEOUT_MS,
  timers,
  get,
  getByCode,
  isBusy,
  snapshot,
  create,
  join,
  joinWaiting,
  start,
  play,
  pass,
  callSam,
  timeoutTurn,
  leave,
  stop,
  removeRoom,
  serialize,
  restore,
  watchTurn,
  watchLobby,
  clearTimer,
  finish,
  calculateSettlement,
  getNativeDiagnostics: diagnostics
};
