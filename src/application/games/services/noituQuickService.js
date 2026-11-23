"use strict";

const engine = require("../../../domain/games/engines/noituEngine");
const nativeCore = require("../../../../native");

if (nativeCore.getNoituQuickServiceDiagnostics().active) {
  const DURATION_MS = 60_000;
  const CORRECT_BONUS_MS = 1_000;
  const WRONG_PENALTY_MS = 5_000;

  function toWireGame(game) {
    if (!game || typeof game !== "object") return game;
    return {
      ...game,
      players: game.players instanceof Map
        ? Array.from(game.players.values(), player => ({
            uid: String(player.uid),
            name: String(player.name || "Player"),
            points: Number(player.points) || 0
          }))
        : Array.isArray(game.players) ? game.players : [],
      used: game.used instanceof Set
        ? Array.from(game.used, String)
        : Array.isArray(game.used) ? game.used : [],
      history: Array.isArray(game.history) ? game.history.map(String) : []
    };
  }

  function toWireSession(session) {
    return { ...session, game: toWireGame(session?.game) };
  }

  function fromWireGame(game) {
    if (!game || typeof game !== "object") return null;
    return {
      ...game,
      players: new Map((Array.isArray(game.players) ? game.players : [])
        .map(player => [String(player.uid), player])),
      used: new Set((Array.isArray(game.used) ? game.used : []).map(String)),
      history: Array.isArray(game.history) ? game.history.map(String) : []
    };
  }

  function fromWireSession(session) {
    if (!session || typeof session !== "object") return null;
    return { ...session, game: fromWireGame(session.game) };
  }

  function applySession(threadId, rawSession, targetSession = null) {
    if (!rawSession || typeof rawSession !== "object") return null;
    const key = String(threadId);
    const hydrated = fromWireSession(rawSession);
    const current = targetSession || Map.prototype.get.call(sessions, key);
    if (!current) {
      Map.prototype.set.call(sessions, key, hydrated);
      return hydrated;
    }

    if (current.game && hydrated.game) {
      if (current.game.players instanceof Map && hydrated.game.players instanceof Map) {
        const players = current.game.players;
        players.clear();
        for (const [uid, player] of hydrated.game.players) players.set(uid, player);
        hydrated.game.players = players;
      }
      if (current.game.used instanceof Set && hydrated.game.used instanceof Set) {
        const used = current.game.used;
        used.clear();
        for (const phrase of hydrated.game.used) used.add(phrase);
        hydrated.game.used = used;
      }
      Object.assign(current.game, hydrated.game);
      hydrated.game = current.game;
    }
    Object.assign(current, hydrated);
    return current;
  }

  function invoke(operation, payload = {}) {
    const response = nativeCore.tryNoituQuickServiceOperation(operation, payload);
    if (!response.used) {
      throw new Error("Rust Nối Từ Tốc Độ service không khả dụng: " +
        (nativeCore.getNoituQuickServiceDiagnostics().lastError || "native addon chưa được build"));
    }
    return response.value;
  }

  class NativeSessionCache extends Map {
    set(threadId, session) {
      const key = String(threadId);
      const response = invoke("import", { threadId: key, session: toWireSession(session) });
      const preserved = applySession(key, response.session, session) || session;
      Map.prototype.set.call(this, key, preserved);
      return this;
    }

    delete(threadId) {
      const key = String(threadId);
      invoke("delete", { threadId: key });
      return Map.prototype.delete.call(this, key);
    }

    clear() {
      invoke("clear", {});
      return Map.prototype.clear.call(this);
    }
  }

  const sessions = new NativeSessionCache();

  function snapshot(session) {
    if (!session) return null;
    return {
      threadId: session.threadId,
      playerId: session.playerId,
      playerName: session.playerName,
      status: session.status,
      game: session.game,
      score: session.score,
      correct: session.correct,
      wrong: session.wrong,
      startedAt: session.startedAt,
      expiresAt: session.expiresAt
    };
  }

  function get(threadId) {
    return Map.prototype.get.call(sessions, String(threadId)) || null;
  }

  function remainingMs(session, now = Date.now()) {
    if (!session) return 0;
    const currentTime = Number.isFinite(Number(now)) ? Number(now) : Date.now();
    const result = invoke("remaining_ms", {
      threadId: String(session.threadId || ""),
      session: toWireSession(session),
      now: currentTime
    });
    return Math.max(0, Number(result) || 0);
  }

  function start(threadId, uid, name = "Người chơi", options = {}) {
    const key = String(threadId);
    const randomValue = typeof options.random === "function" ? Number(options.random()) : undefined;
    const now = Number.isFinite(options.now) ? options.now : Date.now();
    const response = invoke("start", {
      threadId: key,
      playerId: String(uid),
      playerName: String(name || "Người chơi"),
      ...(Number.isFinite(randomValue) ? { randomValue } : {}),
      now
    });
    if (response?.session) {
      const session = applySession(key, response.session);
      if (session?.status === "active") Map.prototype.set.call(sessions, key, session);
      return { ...response, session: snapshot(session) };
    }
    return response;
  }

  function submit(threadId, uid, value, now = Date.now()) {
    const key = String(threadId);
    const response = invoke("submit", {
      threadId: key,
      playerId: String(uid),
      value: String(value || ""),
      now: Number.isFinite(now) ? now : Date.now()
    });
    if (response?.session) {
      const session = applySession(key, response.session);
      response.session = snapshot(session);
      if (session?.status === "finished" || response.code === "TIME_UP") {
        Map.prototype.delete.call(sessions, key);
      } else if (session) {
        Map.prototype.set.call(sessions, key, session);
      }
    }
    return response;
  }

  function finish(threadId) {
    const key = String(threadId);
    const response = invoke("finish", { threadId: key });
    if (!response || typeof response !== "object") {
      Map.prototype.delete.call(sessions, key);
      return null;
    }
    const session = applySession(key, response);
    Map.prototype.delete.call(sessions, key);
    return snapshot(session);
  }

  function scheduleExpiry(threadId, now = Date.now()) {
    const key = String(threadId);
    const response = invoke("schedule_expiry", {
      threadId: key,
      now: Number.isFinite(now) ? now : Date.now()
    });
    if (!response?.session) return null;
    const session = applySession(key, response.session);
    Map.prototype.set.call(sessions, key, session);
    return {
      deadlineAt: Number(response.deadlineAt),
      token: Number(response.timeoutToken),
      session: snapshot(session)
    };
  }

  function expire(threadId, deadlineAt, token, now = Date.now()) {
    const key = String(threadId);
    const response = invoke("expire", {
      threadId: key,
      expectedDeadlineAt: Number(deadlineAt),
      expectedTimeoutToken: Number(token),
      now: Number.isFinite(now) ? now : Date.now()
    });
    if (!response?.session) return null;
    const session = applySession(key, response.session);
    Map.prototype.delete.call(sessions, key);
    return snapshot(session);
  }

  function stop(threadId, uid) {
    const key = String(threadId);
    const response = invoke("stop", { threadId: key, playerId: String(uid) });
    if (response?.session) {
      const session = applySession(key, response.session);
      Map.prototype.delete.call(sessions, key);
      return { ...response, session: snapshot(session) };
    }
    return response;
  }

  function getNativeDiagnostics() {
    return nativeCore.getNoituQuickServiceDiagnostics();
  }

  module.exports = {
    DURATION_MS,
    CORRECT_BONUS_MS,
    WRONG_PENALTY_MS,
    get,
    start,
    submit,
    finish,
    scheduleExpiry,
    expire,
    stop,
    remainingMs,
    sessions,
    getNativeDiagnostics
  };
} else {
const sessions = new Map();

const DURATION_MS = 60_000;
const CORRECT_BONUS_MS = 1_000;
const WRONG_PENALTY_MS = 5_000;

function snapshot(session) {
  return {
    threadId: session.threadId,
    playerId: session.playerId,
    playerName: session.playerName,
    status: session.status,
    game: session.game,
    score: session.score,
    correct: session.correct,
    wrong: session.wrong,
    startedAt: session.startedAt,
    expiresAt: session.expiresAt
  };
}

function remainingMs(session, now = Date.now()) {
  return Math.max(0, session.expiresAt - now);
}

function get(threadId) {
  return sessions.get(String(threadId)) || null;
}

function start(threadId, uid, name = "Người chơi", options = {}) {
  const key = String(threadId);
  const current = sessions.get(key);
  if (current?.status === "active" && remainingMs(current, options.now) > 0) {
    return { ok: false, code: "RUNNING", session: snapshot(current) };
  }

  const now = Number.isFinite(options.now) ? options.now : Date.now();
  const game = engine.createSession(key, String(uid), name, options.random, now);
  const session = {
    threadId: key,
    playerId: String(uid),
    playerName: String(name || "Người chơi"),
    status: "active",
    game,
    score: 0,
    correct: 0,
    wrong: 0,
    startedAt: now,
    expiresAt: now + DURATION_MS
  };
  sessions.set(key, session);
  return { ok: true, session: snapshot(session) };
}

function submit(threadId, uid, value, now = Date.now()) {
  const key = String(threadId);
  const session = sessions.get(key);
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  if (session.playerId !== String(uid)) return { ok: false, code: "NOT_PLAYER" };
  if (remainingMs(session, now) <= 0) {
    const ended = finish(key);
    return { ok: false, code: "TIME_UP", session: ended };
  }

  const result = engine.play(session.game, uid, value, now);
  if (result.ok) {
    session.score += 1;
    session.correct += 1;
    session.expiresAt += CORRECT_BONUS_MS;
    return {
      ok: true,
      code: "CORRECT",
      phrase: result.phrase,
      score: session.score,
      remainingMs: remainingMs(session, now),
      session: snapshot(session)
    };
  }

  if (["WRONG_LINK", "INVALID_PHRASE", "DUPLICATE"].includes(result.code)) {
    session.wrong += 1;
    session.expiresAt -= WRONG_PENALTY_MS;
    if (remainingMs(session, now) <= 0) {
      const ended = finish(key);
      return { ok: false, code: "TIME_UP", reason: result.code, session: ended };
    }
    return {
      ok: false,
      code: result.code,
      expected: result.expected,
      remainingMs: remainingMs(session, now),
      session: snapshot(session)
    };
  }

  return { ...result, remainingMs: remainingMs(session, now), session: snapshot(session) };
}

function finish(threadId) {
  const key = String(threadId);
  const session = sessions.get(key);
  if (!session) return null;
  session.status = "finished";
  session.game.status = "finished";
  sessions.delete(key);
  return snapshot(session);
}

function scheduleExpiry(threadId, now = Date.now()) {
  const session = get(threadId);
  if (!session || session.status !== "active") return null;
  const deadlineAt = Number(session.expiresAt) || 0;
  if (deadlineAt <= 0) return null;
  const token = (Number(session._expiryToken) || 0) + 1;
  session._expiryToken = token;
  session.expiryDeadlineAt = deadlineAt;
  return { deadlineAt, token, session: snapshot(session) };
}

function expire(threadId, deadlineAt, token, now = Date.now()) {
  const session = get(threadId);
  if (!session || session.status !== "active") return null;
  if (Number(session.expiryDeadlineAt) !== Number(deadlineAt) ||
      Number(session._expiryToken) !== Number(token) ||
      Number(session.expiresAt) !== Number(deadlineAt) ||
      Number(now) < Number(deadlineAt)) return null;
  return finish(threadId);
}

function stop(threadId, uid) {
  const session = sessions.get(String(threadId));
  if (!session) return { ok: false, code: "NO_GAME" };
  if (session.playerId !== String(uid)) return { ok: false, code: "NOT_PLAYER" };
  return { ok: true, session: finish(threadId) };
}

module.exports = {
  DURATION_MS,
  CORRECT_BONUS_MS,
  WRONG_PENALTY_MS,
  get,
  start,
  submit,
  finish,
  scheduleExpiry,
  expire,
  stop,
  remainingMs,
  sessions
};

}
