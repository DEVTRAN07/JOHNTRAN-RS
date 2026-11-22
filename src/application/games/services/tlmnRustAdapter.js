"use strict";

const crypto = require("node:crypto");

function createTlmnRustAdapter(legacy, nativeCore) {
  const { roomsByGroup, roomsByCode, timers } = legacy;
  const legacyRemoveRoom = legacy.removeRoom;
  const legacyClearTimer = legacy.clearTimer;

  function diagnostics() {
    return nativeCore.getTlmnServiceDiagnostics?.() || { active: false };
  }

  function invoke(operation, payload = {}) {
    const response = nativeCore.tryTlmnServiceOperation(operation, payload);
    if (!response?.used) {
      const status = diagnostics();
      throw new Error("Rust Tiến Lên service is not available: " +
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
    const old = roomsByGroup.get(key);
    if (old && String(old.id) !== code) roomsByCode.delete(String(old.id));
    roomsByGroup.set(key, room);
    if (code) roomsByCode.set(code, room);
    return room;
  }

  function stableJson(value) {
    if (value === undefined) return "undefined";
    if (value === null || typeof value !== "object") return JSON.stringify(value);
    if (Array.isArray(value)) return "[" + value.map(stableJson).join(",") + "]";
    return "{" + Object.keys(value).sort().map(key =>
      JSON.stringify(key) + ":" + stableJson(value[key])
    ).join(",") + "}";
  }

  function sameJson(left, right) {
    return stableJson(left) === stableJson(right);
  }

  function applyRoom(rawRoom, target = null) {
    if (!rawRoom || typeof rawRoom !== "object" || Array.isArray(rawRoom)) return null;
    const key = String(rawRoom.threadId || "");
    if (!key) return null;
    const current = target || roomsByGroup.get(key) || null;
    const passed = Array.isArray(rawRoom.passed) ? rawRoom.passed.map(String) : [];
    const next = {};
    if (current) {
      if (current.passed instanceof Set) {
        current.passed.clear();
        for (const uid of passed) current.passed.add(uid);
        next.passed = current.passed;
      } else {
        next.passed = new Set(passed);
      }
      for (const [property, value] of Object.entries(rawRoom)) {
        if (property === "passed") continue;
        if (property === "players" && Array.isArray(current.players) && Array.isArray(value)) {
          if (sameJson(current.players, value)) {
            next.players = current.players;
          } else {
            current.players.splice(0, current.players.length, ...value.map(item => ({ ...item })));
            next.players = current.players;
          }
          continue;
        }
        next[property] = sameJson(current[property], value) ? current[property] : value;
      }
      Object.assign(current, next);
      return cacheRoom(current);
    }
    Object.assign(next, rawRoom);
    next.passed = new Set(passed);
    return cacheRoom(next);
  }

  function applyResult(result, preferredTarget = null) {
    if (!result || typeof result !== "object") return result;
    const raw = result.state && typeof result.state === "object" ? result.state : null;
    if (!raw) return result;
    const state = applyRoom(raw, preferredTarget);
    return { ...result, state };
  }

  function get(threadId) {
    const key = String(threadId || "");
    if (!key) return null;
    const cached = roomsByGroup.get(key);
    if (cached) return cached;
    const room = invoke("get", { threadId: key });
    return room ? applyRoom(room) : null;
  }

  function getByCode(code) {
    const key = String(code || "").trim();
    if (!key) return null;
    const cached = roomsByCode.get(key);
    if (cached) return cached;
    const room = invoke("get_by_code", { code: key });
    return room ? applyRoom(room) : null;
  }

  function syncRoom(room) {
    if (!room || typeof room !== "object") return null;
    const key = String(room.threadId || "");
    if (!key) return null;
    invoke("replace", { threadId: key, room: toWireRoom(room) });
    return room;
  }

  function snapshot(room) {
    if (!room) return null;
    syncRoom(room);
    return invoke("snapshot", { threadId: String(room.threadId) });
  }

  function finishRoom(roomOrThreadId, now = Date.now()) {
    const room = roomOrThreadId && typeof roomOrThreadId === "object"
      ? roomOrThreadId
      : get(roomOrThreadId);
    if (!room || typeof room !== "object") return [];
    const threadId = String(room.threadId || "");
    if (!threadId) return [];
    syncRoom(room);
    const result = applyResult(invoke("finish", {
      threadId,
      now: Number(now) || Date.now()
    }), room);
    if (!result?.ok) return Array.isArray(room.results) ? room.results : [];
    return Array.isArray(result.results) ? result.results
      : Array.isArray(room.results) ? room.results : [];
  }

  function makeCode() {
    let code;
    do { code = String(crypto.randomInt(10000, 100000)); }
    while (roomsByCode.has(code));
    return code;
  }

  function create(threadId, owner, options = {}) {
    const groupId = String(threadId || "");
    if (!groupId || !owner?.uid) return { ok: false, code: "INVALID_INPUT" };
    const existing = get(groupId);
    if (existing && existing.status !== "finished") {
      syncRoom(existing);
      return { ok: false, code: "ROOM_EXISTS", room: snapshot(existing), state: existing };
    }
    const id = String(options.code || makeCode()).trim();
    const bet = Math.max(1000, Math.floor(Number(options.bet) || 5000));
    const mode = options.mode === "demla" ? "demla" : "nhatnhi";
    const gameToken = String(options.gameToken || crypto.randomUUID());
    const previousWinnerUid = String(options.previousWinnerUid || "");
    const result = invoke("create", {
      threadId: groupId,
      id,
      gameToken,
      owner: { uid: String(owner.uid), name: String(owner.name || "Chủ phòng").slice(0, 40) },
      previousWinnerUid,
      bet,
      mode,
      practice: Boolean(options.practice),
      now: Number(options.now) || Date.now()
    });
    if (result?.ok && result.state) {
      const state = applyRoom(result.state);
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
      code: String(code || "").trim(),
      player: {
        uid: String(player?.uid || ""),
        name: String(player?.name || "Người chơi").slice(0, 40),
        ai: Boolean(player?.ai)
      }
    });
    return applyResult(result, current);
  }

  function joinWaiting(threadId, player) {
    const key = String(threadId || "");
    const current = get(key);
    if (!current) return { ok: false, code: "NO_ROOM" };
    syncRoom(current);
    const result = invoke("join_waiting", {
      threadId: key,
      player: {
        uid: String(player?.uid || ""),
        name: String(player?.name || "Người chơi").slice(0, 40),
        ai: Boolean(player?.ai)
      }
    });
    return applyResult(result, current);
  }

  function start(threadId, uid, random = Math.random) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_ROOM" };
    if (room.status !== "waiting") return { ok: false, code: "ALREADY_STARTED" };
    if (Number(room.startCountdownAt) > 0) return { ok: false, code: "STARTING" };
    if (room.ownerId !== String(uid)) return { ok: false, code: "NOT_OWNER" };
    if (!Array.isArray(room.players) || room.players.length < 2) {
      return { ok: false, code: "NEED_TWO_PLAYERS" };
    }
    if (room.players.length > 4) return { ok: false, code: "FULL" };

    const engine = require("../../../domain/games/engines/tlmnEngine");
    const dealt = engine.dealCards(room.players.map(player => String(player.uid)), random);
    const previousWinner = String(room.previousWinnerUid || "");
    if (previousWinner && room.players.some(item => String(item.uid) === previousWinner)) {
      dealt.firstPlayerId = previousWinner;
    }

    // Preserve the explicitly requested, coin-free practice table.
    // Every normal human table receives a fair Rust shuffle/deal.
    if (room.practice && room.practiceWinnerUid &&
        dealt.hands[String(room.practiceWinnerUid)]) {
      const winnerUid = String(room.practiceWinnerUid);
      const deck = engine.createDeck();
      const takeHighest = (rank, count) =>
        engine.sortHand(deck.filter(card => card.rank === rank)).slice(-count);
      const practiceHand = engine.sortHand([
        { rank: 3, suit: "b", id: "3b" },
        ...takeHighest(15, 3),
        ...takeHighest(14, 3),
        ...takeHighest(13, 2),
        ...takeHighest(12, 2),
        ...takeHighest(11, 2)
      ]);
      const usedIds = new Set(practiceHand.map(card => card.id));
      const remaining = engine.shuffleDeck(random).filter(card => !usedIds.has(card.id));
      const opponents = room.players.map(item => String(item.uid)).filter(id => id !== winnerUid);
      const hands = { [winnerUid]: practiceHand };
      for (const opponentUid of opponents) hands[opponentUid] = [];
      const opponentDealCount = opponents.length * 13;
      remaining.slice(0, opponentDealCount).forEach((card, index) => {
        hands[opponents[index % opponents.length]].push(card);
      });
      for (const opponentUid of opponents) hands[opponentUid] = engine.sortHand(hands[opponentUid]);
      dealt.hands = hands;
      dealt.remainingDeck = remaining.slice(opponentDealCount);
      dealt.firstPlayerId = winnerUid;
    }

    syncRoom(room);
    const result = applyResult(invoke("start", {
      threadId: key,
      uid: String(uid),
      hands: dealt.hands,
      firstPlayerId: dealt.firstPlayerId,
      remainingDeck: dealt.remainingDeck,
      previousWinnerUid: previousWinner,
      now: Date.now()
    }), room);
    if (!result?.ok) return result;
    clearTimer(key);

    if (result.finishWhiteHand || room.whiteHand) {
      const whiteHand = result.whiteHand || room.whiteHand;
      delete result.finishWhiteHand;
      const results = finishRoom(room);
      return {
        ...result,
        finished: true,
        whiteHand: room.whiteHand || whiteHand,
        results,
        room: snapshot(room),
        state: room,
        firstPlayerId: dealt.firstPlayerId
      };
    }

    delete result.finishWhiteHand;
    return {
      ...result,
      finished: false,
      room: snapshot(room),
      state: room,
      firstPlayerId: dealt.firstPlayerId
    };
  }

  function timeoutTurn(threadId, uid, expected = null) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_GAME" };
    if (room.cancelPending) return { ok: false, code: "CANCEL_PENDING" };
    syncRoom(room);
    const payload = { threadId: key, uid: String(uid || "") };
    if (expected && typeof expected === "object") {
      payload.expectedRoomId = String(expected.roomId || "");
      payload.expectedGameToken = String(expected.gameToken || "");
      payload.expectedTurnVersion = Number(expected.turnVersion);
      payload.expectedPlayedCount = Number(expected.playedCount);
    }
    const result = applyResult(invoke("timeout", payload), room);
    if (!result?.ok) return result;

    const finishThreeSpades = Boolean(result.finishThreeSpades);
    const finishReason = result.finishReason;
    if (finishThreeSpades || finishReason) {
      delete result.finishThreeSpades;
      delete result.finishReason;
      const results = finishRoom(room);
      syncRoom(room);
      return {
        ...result,
        finished: true,
        results,
        room: snapshot(room),
        state: room
      };
    }
    return result;
  }

  function play(threadId, uid, input) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_GAME" };
    if (room.cancelPending) return { ok: false, code: "CANCEL_PENDING" };
    if (room.status !== "playing") return { ok: false, code: "NO_GAME" };
    const actor = String(uid || "");
    const hand = room.hands?.[actor] || [];
    let cards;
    if (Array.isArray(input)) {
      cards = input;
    } else {
      const parsed = require("../../../domain/games/engines/tlmnEngine").parsePlayText(hand, input);
      if (!parsed.ok) return parsed;
      cards = parsed.cards;
    }
    syncRoom(room);
    const result = applyResult(invoke("play", {
      threadId: key,
      uid: actor,
      cards
    }), room);
    if (!result?.ok) return result;
    const finishReason = result.finishReason;
    if (finishReason) {
      delete result.finishReason;
      const results = finishRoom(room);
      syncRoom(room);
      return {
        ...result,
        finished: true,
        results,
        room: snapshot(room),
        state: room
      };
    }
    return result;
  }

  function pass(threadId, uid) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_GAME" };
    if (room.cancelPending) return { ok: false, code: "CANCEL_PENDING" };
    syncRoom(room);
    const result = applyResult(invoke("pass", {
      threadId: key, uid: String(uid || "")
    }), room);
    if (result?.finishThreeSpades) {
      delete result.finishThreeSpades;
      const results = finishRoom(room);
      syncRoom(room);
      return {
        ...result,
        finished: true,
        results,
        room: snapshot(room),
        state: room
      };
    }
    return result;
  }

  function updateBet(threadId, uid, value) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_ROOM" };
    syncRoom(room);
    const result = invoke("update_bet", {
      threadId: key, uid: String(uid || ""), value: Math.floor(Number(value))
    });
    return applyResult(result, room);
  }

  function updateMode(threadId, uid, mode) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_ROOM" };
    syncRoom(room);
    const result = invoke("update_mode", {
      threadId: key, uid: String(uid || ""), mode: String(mode || "").toLowerCase()
    });
    return applyResult(result, room);
  }

  function isBusy(threadId) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return false;
    syncRoom(room);
    return Boolean(invoke("is_busy", { threadId: key }));
  }

  function clearTimer(threadId) {
    return legacyClearTimer(threadId);
  }

  function removeRoom(threadId) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return null;
    syncRoom(room);
    invoke("remove", { threadId: key });
    return legacyRemoveRoom(key);
  }

  function leave(threadId, uid) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return { ok: false, code: "NO_ROOM" };
    syncRoom(room);
    const result = applyResult(invoke("leave", {
      threadId: key,
      uid: String(uid || ""),
      now: Date.now()
    }), room);
    if (!result?.ok) return result;
    if (result.empty) {
      clearTimer(key);
      legacyRemoveRoom(key);
      return result;
    }
    if (result.finished || result.state?.status === "finished") clearTimer(key);
    return { ...result, room: snapshot(room), state: room };
  }

  function stop(threadId, uid) {
    const room = get(threadId);
    if (!room) return { ok: false, code: "NO_ROOM" };
    if (room.ownerId !== String(uid)) return { ok: false, code: "NOT_OWNER" };
    const state = removeRoom(threadId);
    return { ok: true, state };
  }

  function cancel(threadId) {
    return removeRoom(threadId);
  }

  function resetToWaiting(threadId) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return false;
    syncRoom(room);
    const reset = Boolean(invoke("reset_to_waiting", { threadId: key }));
    if (!reset) return false;
    clearTimer(key);
    const updated = invoke("get", { threadId: key });
    applyRoom(updated, room);
    return true;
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
    if (!saved || typeof saved !== "object" || !saved.threadId) return null;
    const threadId = String(saved.threadId);
    const result = invoke("restore", {
      threadId,
      room: saved,
      now: Date.now()
    });
    if (!result) return null;
    return applyRoom(result);
  }

  function listActive() {
    const rooms = invoke("list", {});
    return (Array.isArray(rooms) ? rooms : [])
      .map(room => applyRoom(room))
      .filter(room => room && room.status === "playing")
      .map(snapshot);
  }

  function watchTurn(threadId, callback, timeoutMs = legacy.MOVE_TIMEOUT_MS || 60_000) {
    const key = String(threadId || "");
    legacyClearTimer(key);
    const cached = get(key);
    if (!cached || cached.status !== "playing" || !cached.turnUid) return false;
    syncRoom(cached);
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
        room: current,
        snapshot: snapshot(current),
        uid,
        player: Array.isArray(current.players)
          ? current.players.find(item => String(item.uid) === uid) || null
          : null,
        playedCount,
        turnVersion,
        roomId,
        gameToken
      })).catch(() => {});
    }, Math.max(0, Number(timeoutMs) || legacy.MOVE_TIMEOUT_MS || 60_000));
    timer.unref?.();
    timers.set(key, timer);
    return true;
  }

  function watchLobby(threadId, callback, timeoutMs = legacy.LOBBY_TIMEOUT_MS || 5 * 60_000) {
    const key = String(threadId || "");
    legacyClearTimer(key);
    const cached = get(key);
    if (!cached || cached.status !== "waiting") return false;
    syncRoom(cached);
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
      Promise.resolve(callback?.({
        room: snapshot(current),
        state: current,
        roomId,
        gameToken,
        createdAt
      })).catch(() => {});
    }, Math.max(0, Number(timeoutMs) || legacy.LOBBY_TIMEOUT_MS || 5 * 60_000));
    timer.unref?.();
    timers.set(key, timer);
    return true;
  }

  return {
    roomsByGroup,
    roomsByCode,
    timers,
    get,
    getByCode,
    isBusy,
    snapshot,
    finishRoom,
    create,
    join,
    joinWaiting,
    start,
    play,
    pass,
    timeoutTurn,
    leave,
    updateBet,
    updateMode,
    clearTimer,
    resetToWaiting,
    removeRoom,
    stop,
    watchTurn,
    watchLobby,
    cancel,
    serialize,
    restore,
    listActive,
    getNativeDiagnostics: diagnostics
  };
}

module.exports = { createTlmnRustAdapter };
