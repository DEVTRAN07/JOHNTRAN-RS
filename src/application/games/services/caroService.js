"use strict";

const engine = require("../../../domain/games/engines/caroEngine");
const nativeCore = require("../../../../native");

if (nativeCore.getCaroServiceDiagnostics().active) {
  const MOVE_TIMEOUT_MS = 60 * 1000;
  const LOBBY_TIMEOUT_MS = 5 * 60 * 1000;
  const sessions = new Map();
  const timers = new Map();

  function clearTimer(threadId) {
    const key = String(threadId);
    const timer = timers.get(key);
    if (timer) clearTimeout(timer);
    timers.delete(key);
  }

  function cacheSession(session, fallbackThreadId = "") {
    const key = String(session?.threadId ?? fallbackThreadId ?? "");
    if (!key) return null;
    if (session && typeof session === "object") {
      sessions.set(key, session);
      return session;
    }
    sessions.delete(key);
    return null;
  }

  function syncSessionResult(operation, payload, value) {
    if (value?.session && typeof value.session === "object") {
      cacheSession(value.session);
      return;
    }
    if (value && typeof value === "object" && value.threadId != null) {
      cacheSession(value);
      return;
    }
    if (operation === "finish" || (operation === "stop" && value == null)) {
      cacheSession(null, payload.threadId);
    }
  }

  function run(operation, payload = {}, refresh = true) {
    const result = nativeCore.tryCaroServiceOperation(operation, payload);
    if (!result.used) {
      throw new Error("Rust Caro service không khả dụng: " +
        (nativeCore.getCaroServiceDiagnostics().lastError || "addon chưa được build"));
    }
    if (refresh) syncSessionResult(operation, payload, result.value);
    return result.value;
  }

  function refreshSessions() {
    const result = nativeCore.tryCaroServiceOperation("list", {});
    if (!result.used || !Array.isArray(result.value)) return;
    sessions.clear();
    for (const session of result.value) {
      if (session && session.threadId != null) sessions.set(String(session.threadId), session);
    }
  }

  function get(threadId) {
    const key = String(threadId);
    const session = run("get", { threadId: key }, false);
    cacheSession(session, key);
    return session;
  }

  function isBusy(threadId) {
    const session = get(threadId);
    return Boolean(session && session.status !== "ended");
  }

  function isPlaying(threadId) {
    return get(threadId)?.status === "active";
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

    const timer = setTimeout(() => {
      if (timers.get(key) !== timer) return;
      timers.delete(key);
      const timeoutSnapshot = run("validate_turn_timeout", {
        threadId: key,
        expectedGeneration: ticket.expectedGeneration,
        expectedMoves: ticket.expectedMoves,
        expectedSymbol: ticket.expectedSymbol,
        expectedUid: ticket.expectedUid,
        expectedDeadlineAt: ticket.deadlineAt,
        expectedTimeoutToken: ticket.timeoutToken,
        now: Date.now()
      }, false);
      if (!timeoutSnapshot?.session) return;
      Promise.resolve(onTimeout?.({
        session: timeoutSnapshot.session,
        player: timeoutSnapshot.player || ticket.player,
        symbol: timeoutSnapshot.symbol || ticket.symbol
      })).catch(() => {});
    }, Math.max(0, Number(ticket.deadlineAt) - Date.now()));
    timer.unref?.();
    timers.set(key, timer);
    return true;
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

    const timer = setTimeout(() => {
      if (timers.get(key) !== timer) return;
      timers.delete(key);
      const expiredSession = run("expire_lobby", {
        threadId: key,
        expectedGeneration: ticket.expectedGeneration,
        expectedDeadlineAt: ticket.deadlineAt,
        expectedTimeoutToken: ticket.timeoutToken,
        now: Date.now()
      });
      if (!expiredSession) return;
      Promise.resolve(onTimeout?.({ session: expiredSession })).catch(() => {});
    }, Math.max(0, Number(ticket.deadlineAt) - Date.now()));
    timer.unref?.();
    timers.set(key, timer);
    return true;
  }

  refreshSessions();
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
} else {
const MOVE_TIMEOUT_MS = 60 * 1000;
const LOBBY_TIMEOUT_MS = 5 * 60 * 1000;
const sessions = new Map();
const timers = new Map();

function opposite(symbol) {
  return symbol === "X" ? "O" : "X";
}

function clearTimer(threadId) {
  const key = String(threadId);
  const timer = timers.get(key);
  if (timer) clearTimeout(timer);
  timers.delete(key);
}

function get(threadId) {
  return sessions.get(String(threadId)) || null;
}

// A waiting PvP lobby and an active match both occupy the group.
function isBusy(threadId) {
  const session = get(threadId);
  return Boolean(session && session.status !== "ended");
}

function isPlaying(threadId) {
  return get(threadId)?.status === "active";
}

function makePlayer(uid, name, kind = "human") {
  return {
    uid: String(uid),
    name: String(name || (kind === "bot" ? "Bot AI" : "Người chơi")).slice(0, 40),
    kind
  };
}

function canStart(threadId) {
  return !isBusy(threadId);
}

function startSolo(threadId, options = {}) {
  const key = String(threadId);
  if (!canStart(key)) return { ok: false, code: "RUNNING", session: get(key) };

  const humanSymbol = String(options.symbol || "X").toUpperCase() === "O" ? "O" : "X";
  const botSymbol = opposite(humanSymbol);
  const human = makePlayer(options.uid, options.name);
  const bot = makePlayer("BOT", options.botName || "Bot AI", "bot");
  const players = { X: humanSymbol === "X" ? human : bot, O: humanSymbol === "O" ? human : bot };
  const humanFirst = options.humanFirst !== false;
  const turnSymbol = humanFirst ? humanSymbol : botSymbol;

  const session = {
    threadId: key,
    mode: "solo",
    status: "active",
    ownerId: String(options.uid),
    players,
    board: engine.createBoard(),
    turnSymbol,
    turnUid: players[turnSymbol].uid,
    moves: 0,
    createdAt: Date.now(),
    startedAt: Date.now(),
    updatedAt: Date.now()
  };
  sessions.set(key, session);
  return { ok: true, session };
}

function startPvp(threadId, options = {}) {
  const key = String(threadId);
  if (!canStart(key)) return { ok: false, code: "RUNNING", session: get(key) };

  const hostSymbol = String(options.symbol || "X").toUpperCase() === "O" ? "O" : "X";
  const guestSymbol = opposite(hostSymbol);
  const host = makePlayer(options.uid, options.name);
  const session = {
    threadId: key,
    mode: "pvp",
    status: "waiting",
    ownerId: String(options.uid),
    hostSymbol,
    players: { X: null, O: null, [hostSymbol]: host, [guestSymbol]: null },
    board: engine.createBoard(),
    turnSymbol: "X",
    turnUid: null,
    moves: 0,
    createdAt: Date.now(),
    startedAt: null,
    updatedAt: Date.now()
  };
  sessions.set(key, session);
  return { ok: true, session };
}

function join(threadId, uid, name) {
  const session = get(threadId);
  if (!session) return { ok: false, code: "NO_GAME" };
  if (session.mode !== "pvp" || session.status !== "waiting") {
    return { ok: false, code: "NOT_WAITING" };
  }
  if (String(uid) === session.ownerId) return { ok: false, code: "OWNER_CANNOT_JOIN" };

  const symbol = opposite(session.hostSymbol);
  if (session.players[symbol]) return { ok: false, code: "FULL" };
  session.players[symbol] = makePlayer(uid, name);
  session.status = "active";
  session.turnSymbol = "X";
  session.turnUid = session.players.X.uid;
  session.startedAt = Date.now();
  session.updatedAt = Date.now();
  clearTimer(threadId);
  return { ok: true, session, player: session.players[symbol], count: 2 };
}

function applyCell(session, cellNumber, symbol) {
  const placed = engine.placeMove(session.board, cellNumber, symbol);
  if (!placed.ok) return placed;

  session.moves += 1;
  session.updatedAt = Date.now();
  if (placed.won) {
    session.status = "ended";
    clearTimer(session.threadId);
    return { ok: true, ...placed, finished: true, winnerSymbol: symbol, draw: false, session };
  }
  if (placed.draw) {
    session.status = "ended";
    clearTimer(session.threadId);
    return { ok: true, ...placed, finished: true, winnerSymbol: null, draw: true, session };
  }

  session.turnSymbol = opposite(symbol);
  session.turnUid = session.players[session.turnSymbol]?.uid || null;
  return { ok: true, ...placed, finished: false, winnerSymbol: null, draw: false, session };
}

function move(threadId, uid, cellNumber) {
  const session = get(threadId);
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  const symbol = session.turnSymbol;
  const player = session.players[symbol];
  const playerSymbol = ["X", "O"].find(value =>
    session.players[value]?.kind === "human" && session.players[value]?.uid === String(uid)
  );
  if (!playerSymbol) return { ok: false, code: "NOT_PLAYER", session };
  if (playerSymbol !== symbol || !player || player.kind !== "human" || player.uid !== String(uid)) {
    return { ok: false, code: "NOT_TURN", session };
  }
  return applyCell(session, cellNumber, symbol);
}

function botMove(threadId) {
  const session = get(threadId);
  if (!session || session.status !== "active" || session.mode !== "solo") {
    return { ok: false, code: "NO_BOT_TURN" };
  }
  const player = session.players[session.turnSymbol];
  if (!player || player.kind !== "bot") return { ok: false, code: "NO_BOT_TURN" };
  const cell = engine.chooseAiMove(session.board, session.turnSymbol);
  if (cell === null) return { ok: false, code: "BOARD_FULL" };
  return applyCell(session, cell, session.turnSymbol);
}

function resign(threadId, uid) {
  const session = get(threadId);
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  const symbol = ["X", "O"].find(value => session.players[value]?.uid === String(uid));
  if (!symbol || session.players[symbol]?.kind !== "human") {
    return { ok: false, code: "NOT_PLAYER" };
  }
  const winnerSymbol = opposite(symbol);
  session.status = "ended";
  session.updatedAt = Date.now();
  clearTimer(threadId);
  return {
    ok: true,
    finished: true,
    session,
    loserSymbol: symbol,
    winnerSymbol,
    reason: "resign",
    draw: false
  };
}

function leave(threadId, uid) {
  const session = get(threadId);
  if (!session) return { ok: false, code: "NO_GAME" };
  if (session.status === "waiting") {
    if (session.ownerId !== String(uid)) return { ok: false, code: "NOT_PLAYER" };
    session.status = "ended";
    clearTimer(threadId);
    return { ok: true, cancelled: true, session };
  }
  if (session.mode === "solo") {
    if (session.ownerId !== String(uid)) return { ok: false, code: "NOT_PLAYER" };
    session.status = "ended";
    clearTimer(threadId);
    return { ok: true, cancelled: true, session };
  }
  return resign(threadId, uid);
}

function stop(threadId) {
  const session = get(threadId);
  if (!session) return null;
  session.status = "ended";
  session.updatedAt = Date.now();
  clearTimer(threadId);
  return session;
}

function finish(threadId) {
  clearTimer(threadId);
  return sessions.delete(String(threadId));
}

function watchTurn(threadId, onTimeout) {
  const key = String(threadId);
  clearTimer(key);
  const session = get(key);
  if (!session || session.status !== "active") return false;

  const symbol = session.turnSymbol;
  const player = session.players[symbol];
  if (!player || player.kind !== "human" || !player.uid) return false;
  const expectedMoves = session.moves;

  const timer = setTimeout(() => {
    if (timers.get(key) !== timer) return;
    timers.delete(key);
    const current = get(key);
    if (current !== session || current.status !== "active" ||
        current.moves !== expectedMoves ||
        current.turnSymbol !== symbol ||
        current.turnUid !== player.uid) return;
    Promise.resolve(onTimeout?.({ session: current, player, symbol }))
      .catch(() => {});
  }, MOVE_TIMEOUT_MS);
  timer.unref?.();
  timers.set(key, timer);
  return true;
}

function watchLobby(threadId, onTimeout) {
  const key = String(threadId);
  clearTimer(key);
  const session = get(key);
  if (!session || session.status !== "waiting") return false;

  const timer = setTimeout(() => {
    if (timers.get(key) !== timer) return;
    timers.delete(key);
    const current = get(key);
    if (current !== session || current.status !== "waiting") return;
    current.status = "ended";
    Promise.resolve(onTimeout?.({ session: current }))
      .catch(() => {});
  }, LOBBY_TIMEOUT_MS);
  timer.unref?.();
  timers.set(key, timer);
  return true;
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
  timers
};

}
