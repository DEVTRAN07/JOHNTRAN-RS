"use strict";

const nativeCore = require("../../../../native");
const { createSharedGameTimerScheduler } = require("../runtime/gameTimerScheduler");

const rustDiagnostics = nativeCore.getCaroServiceDiagnostics();
if (!rustDiagnostics.active) {
  throw new Error(
    "Rust game service bắt buộc phải được build và kích hoạt: " +
    (rustDiagnostics.lastError || rustDiagnostics.loadError || "native addon chưa hoạt động")
  );
}

const MOVE_TIMEOUT_MS = 60 * 1000;
const LOBBY_TIMEOUT_MS = 5 * 60 * 1000;
const timerScheduler = createSharedGameTimerScheduler("caro", nativeCore);
const timers = timerScheduler.timers;

function clearTimer(threadId) {
  return timerScheduler.cancel(String(threadId));
}

function run(operation, payload = {}) {
  const result = nativeCore.tryCaroServiceOperation(operation, payload);
  if (!result.used) {
    throw new Error("Rust Caro service không khả dụng: " +
      (nativeCore.getCaroServiceDiagnostics().lastError || "addon chưa được build"));
  }
  return result.value;
}

function listSessions() {
  const value = run("list", {});
  return Array.isArray(value) ? value : [];
}

function get(threadId) {
  return run("get", { threadId: String(threadId) });
}

// Compatibility facade: the Rust store owns session state; no JS Map mirror remains.
const sessions = Object.freeze({
  get(threadId) {
    const value = get(threadId);
    return value == null ? undefined : value;
  },
  has(threadId) {
    return get(threadId) != null;
  },
  set(threadId, session) {
    run("import", {
      threadId: String(threadId),
      session: session && typeof session === "object" ? session : {}
    });
    return this;
  },
  delete(threadId) {
    return Boolean(run("finish", { threadId: String(threadId) }));
  },
  clear() {
    run("clear", {});
  },
  values() {
    return listSessions().values();
  },
  keys() {
    return listSessions().map(session => String(session.threadId)).values();
  },
  entries() {
    return listSessions().map(session => [String(session.threadId), session]).values();
  },
  forEach(callback, thisArg) {
    if (typeof callback !== "function") throw new TypeError("callback must be a function");
    for (const [key, value] of this.entries()) callback.call(thisArg, value, key, this);
  },
  get size() {
    return listSessions().length;
  },
  [Symbol.iterator]() {
    return this.entries();
  }
});

function isBusy(threadId) {
  return run("is_busy", { threadId: String(threadId) }) === true;
}

function isPlaying(threadId) {
  return run("is_playing", { threadId: String(threadId) }) === true;
}

function startSolo(threadId, options = {}) {
  return run("start_solo", {
    threadId: String(threadId),
    uid: String(options.uid),
    name: String(options.name || "Người chơi"),
    symbol: String(options.symbol || "X"),
    botName: String(options.botName || "Bot AI"),
    humanFirst: options.humanFirst !== false,
    now: Number.isFinite(options.now) ? options.now : Date.now()
  });
}

function startPvp(threadId, options = {}) {
  return run("start_pvp", {
    threadId: String(threadId),
    uid: String(options.uid),
    name: String(options.name || "Người tạo phòng"),
    symbol: String(options.symbol || "X"),
    now: Number.isFinite(options.now) ? options.now : Date.now()
  });
}

function join(threadId, uid, name) {
  const result = run("join", {
    threadId: String(threadId),
    uid: String(uid),
    name: String(name || "Người chơi"),
    now: Date.now()
  });
  if (result?.ok) clearTimer(threadId);
  return result;
}

function move(threadId, uid, cellNumber) {
  const result = run("move", {
    threadId: String(threadId),
    uid: String(uid),
    cellNumber: Number(cellNumber),
    now: Date.now()
  });
  if (result?.finished) clearTimer(threadId);
  return result;
}

function botMove(threadId) {
  const result = run("bot_move", { threadId: String(threadId), now: Date.now() });
  if (result?.finished) clearTimer(threadId);
  return result;
}

function resign(threadId, uid) {
  const result = run("resign", { threadId: String(threadId), uid: String(uid), now: Date.now() });
  if (result?.ok) clearTimer(threadId);
  return result;
}

function leave(threadId, uid) {
  const result = run("leave", { threadId: String(threadId), uid: String(uid), now: Date.now() });
  if (result?.ok) clearTimer(threadId);
  return result;
}

function stop(threadId) {
  const result = run("stop", { threadId: String(threadId), now: Date.now() });
  if (result) clearTimer(threadId);
  return result;
}

function finish(threadId) {
  clearTimer(threadId);
  return run("finish", { threadId: String(threadId) });
}

function watchTurn(threadId, onTimeout) {
  const key = String(threadId);
  clearTimer(key);
  const ticket = run("schedule_turn_timeout", {
    threadId: key,
    now: Date.now(),
    timeoutMs: MOVE_TIMEOUT_MS
  });
  if (!ticket?.session || !Number.isFinite(Number(ticket.deadlineAt))) return false;

  return timerScheduler.schedule(key, Number(ticket.deadlineAt), () => {
    const timeoutSnapshot = run("validate_turn_timeout", {
      threadId: key,
      expectedGeneration: ticket.expectedGeneration,
      expectedMoves: ticket.expectedMoves,
      expectedSymbol: ticket.expectedSymbol,
      expectedUid: ticket.expectedUid,
      expectedDeadlineAt: ticket.deadlineAt,
      expectedTimeoutToken: ticket.timeoutToken,
      now: Date.now()
    });
    if (!timeoutSnapshot?.session) return;
    return onTimeout?.({
      session: timeoutSnapshot.session,
      player: timeoutSnapshot.player || ticket.player,
      symbol: timeoutSnapshot.symbol || ticket.symbol
    });
  });
}

function watchLobby(threadId, onTimeout) {
  const key = String(threadId);
  clearTimer(key);
  const ticket = run("schedule_lobby_timeout", {
    threadId: key,
    now: Date.now(),
    timeoutMs: LOBBY_TIMEOUT_MS
  });
  if (!ticket?.session || !Number.isFinite(Number(ticket.deadlineAt))) return false;

  return timerScheduler.schedule(key, Number(ticket.deadlineAt), () => {
    const expiredSession = run("expire_lobby", {
      threadId: key,
      expectedGeneration: ticket.expectedGeneration,
      expectedDeadlineAt: ticket.deadlineAt,
      expectedTimeoutToken: ticket.timeoutToken,
      now: Date.now()
    });
    if (!expiredSession) return;
    return onTimeout?.({ session: expiredSession });
  });
}

module.exports = {
  MOVE_TIMEOUT_MS,
  LOBBY_TIMEOUT_MS,
  sessions,
  get,
  isBusy,
  isPlaying,
  startSolo,
  startPvp,
  join,
  move,
  botMove,
  resign,
  leave,
  stop,
  finish,
  watchTurn,
  watchLobby,
  timers,
  getNativeDiagnostics: nativeCore.getCaroServiceDiagnostics
};
