"use strict";

const { createSharedGameTimerScheduler } = require("../runtime/gameTimerScheduler");

function createTlmnRustAdapter(legacy, nativeCore) {
  const { roomsByGroup, roomsByCode } = legacy;
  const timerScheduler = createSharedGameTimerScheduler("tlmn", nativeCore);
  const timers = timerScheduler.timers;
  const legacyRemoveRoom = legacy.removeRoom;
  const syncedRoomFingerprints = new WeakMap();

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
    // N-API marshals this plain object directly; only normalize Set -> array.
    return wire;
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
    syncedRoomFingerprints.set(room, stableJson(toWireRoom(room)));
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
    const wireRoom = toWireRoom(room);
    const fingerprint = stableJson(wireRoom);
    if (syncedRoomFingerprints.get(room) === fingerprint) return room;
    invoke("replace", { threadId: key, room: wireRoom });
    syncedRoomFingerprints.set(room, fingerprint);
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

  function create(threadId, owner, options = {}) {
    const groupId = String(threadId || "");
    if (!groupId || !owner?.uid) return { ok: false, code: "INVALID_INPUT" };
    const existing = get(groupId);
    if (existing && existing.status !== "finished") {
      syncRoom(existing);
      return { ok: false, code: "ROOM_EXISTS", room: snapshot(existing), state: existing };
    }
    const id = options.code == null ? "" : String(options.code).trim();
    const bet = Math.max(1000, Math.floor(Number(options.bet) || 5000));
    const mode = options.mode === "demla" ? "demla" : "nhatnhi";
    const gameToken = String(options.gameToken || "");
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

  function start(threadId, uid, random) {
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

    const practice = Boolean(room.practice && room.practiceWinnerUid &&
      room.players.some(item => String(item.uid) === String(room.practiceWinnerUid)));
    const payload = {
      threadId: key,
      uid: String(uid),
      now: Date.now()
    };
    if (typeof random === "function") {
      try {
        const sampleCount = practice ? 103 : 52;
        payload.randomValues = Array.from({ length: sampleCount }, () => {
          const sample = Number(random());
          return Number.isFinite(sample) ? sample : 0;
        });
      } catch {
        return { ok: false, code: "INVALID_DEAL" };
      }
    }

    syncRoom(room);
    const result = applyResult(invoke("deal_and_start", payload), room);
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
        firstPlayerId: result.firstPlayerId || room.turnUid
      };
    }

    delete result.finishWhiteHand;
    return {
      ...result,
      finished: false,
      room: snapshot(room),
      state: room,
      firstPlayerId: result.firstPlayerId || room.turnUid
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
    const payload = { threadId: key, uid: actor };
    if (Array.isArray(input)) {
      payload.cards = input;
    } else {
      payload.input = String(input || "");
    }
    syncRoom(room);
    const result = applyResult(invoke("play", payload), room);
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
    const synchronized = syncRoom(room);
    return Boolean(synchronized && synchronized.status !== "finished");
  }

  function clearTimer(threadId) {
    return timerScheduler.cancel(String(threadId || ""));
  }

  function removeRoom(threadId) {
    const key = String(threadId || "");
    const room = get(key);
    if (!room) return null;
    clearTimer(key);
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

  function calculateSettlement(roomOrThreadId) {
    const room = roomOrThreadId && typeof roomOrThreadId === "object"
      ? roomOrThreadId
      : get(roomOrThreadId);
    if (!room) return null;
    if (room.threadId) syncRoom(room);
    return invoke("calculate_settlement", {
      room: toWireRoom(room),
      now: Date.now()
    });
  }

  function calculateLeftoverPenalty(cards, bet) {
    return Number(invoke("calculate_leftover_penalty", {
      cards: Array.isArray(cards) ? cards : [],
      bet: Math.max(1, Math.floor(Number(bet) || 5_000))
    })) || 0;
  }

  function calculateDeadWeaponPenalty(cards, bet) {
    return Number(invoke("calculate_dead_weapon_penalty", {
      cards: Array.isArray(cards) ? cards : [],
      bet: Math.max(1, Math.floor(Number(bet) || 5_000))
    })) || 0;
  }

  function watchTurn(threadId, callback, timeoutMs = legacy.MOVE_TIMEOUT_MS || 60_000) {
    const key = String(threadId || "");
    clearTimer(key);
    const ticket = invoke("schedule_turn_timeout", {
      threadId: key,
      now: Date.now(),
      timeoutMs: Math.max(1, Number(timeoutMs) || legacy.MOVE_TIMEOUT_MS || 60_000)
    });
    if (!ticket?.room || !Number.isFinite(Number(ticket.deadlineAt))) return false;
    const room = applyRoom(ticket.room, get(key)) || ticket.room;
    return timerScheduler.schedule(key, Number(ticket.deadlineAt), () => {
      const validated = invoke("validate_turn_timeout", {
        threadId: key,
        expectedTurnUid: ticket.expectedTurnUid,
        expectedRoomId: ticket.expectedRoomId,
        expectedGameToken: ticket.expectedGameToken,
        expectedTurnVersion: ticket.expectedTurnVersion,
        expectedPlayedCount: ticket.expectedPlayedCount,
        expectedDeadlineAt: ticket.deadlineAt,
        expectedTimeoutToken: ticket.timeoutToken,
        now: Date.now()
      });
      if (!validated) return;
      const current = applyRoom(validated, room);
      if (!current) return;
      return callback?.({
        room: current,
        snapshot: snapshot(current),
        uid: ticket.expectedTurnUid,
        player: Array.isArray(current.players)
          ? current.players.find(item => String(item.uid) === ticket.expectedTurnUid) || null
          : null,
        playedCount: ticket.expectedPlayedCount,
        turnVersion: ticket.expectedTurnVersion,
        roomId: ticket.expectedRoomId,
        gameToken: ticket.expectedGameToken
      });
    });
  }

  function watchLobby(threadId, callback, timeoutMs = legacy.LOBBY_TIMEOUT_MS || 5 * 60_000) {
    const key = String(threadId || "");
    clearTimer(key);
    const ticket = invoke("schedule_lobby_timeout", {
      threadId: key,
      now: Date.now(),
      timeoutMs: Math.max(1, Number(timeoutMs) || legacy.LOBBY_TIMEOUT_MS || 5 * 60_000)
    });
    if (!ticket?.room || !Number.isFinite(Number(ticket.deadlineAt))) return false;
    const room = applyRoom(ticket.room, get(key)) || ticket.room;
    return timerScheduler.schedule(key, Number(ticket.deadlineAt), () => {
      const validated = invoke("validate_lobby_timeout", {
        threadId: key,
        expectedRoomId: ticket.expectedRoomId,
        expectedGameToken: ticket.expectedGameToken,
        expectedCreatedAt: ticket.expectedCreatedAt,
        expectedDeadlineAt: ticket.deadlineAt,
        expectedTimeoutToken: ticket.timeoutToken,
        now: Date.now()
      });
      if (!validated) return;
      const current = applyRoom(validated, room);
      if (!current) return;
      return callback?.({
        room: snapshot(current),
        state: current,
        roomId: ticket.expectedRoomId,
        gameToken: ticket.expectedGameToken,
        createdAt: ticket.expectedCreatedAt
      });
    });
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
    calculateSettlement,
    calculateLeftoverPenalty,
    calculateDeadWeaponPenalty,
    getNativeDiagnostics: diagnostics
  };
}

module.exports = { createTlmnRustAdapter };
