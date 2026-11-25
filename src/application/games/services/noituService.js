"use strict";

const nativeCore = require("../../../../native");

const rustDiagnostics = nativeCore.getNoituServiceDiagnostics();
if (!rustDiagnostics.active) {
  throw new Error(
    "Rust game service bắt buộc phải được build và kích hoạt: " +
    (rustDiagnostics.lastError || rustDiagnostics.loadError || "native addon chưa hoạt động")
  );
}

function toWireSession(session) {
  return {
    ...session,
    players: session?.players instanceof Map
      ? Array.from(session.players.values(), player => ({
          uid: String(player.uid),
          name: String(player.name || "Player"),
          points: Number(player.points) || 0
        }))
      : Array.isArray(session?.players) ? session.players : [],
    used: session?.used instanceof Set
      ? Array.from(session.used, String)
      : Array.isArray(session?.used) ? session.used : [],
    history: Array.isArray(session?.history) ? session.history.map(String) : []
  };
}

function fromWireSession(session) {
  if (!session || typeof session !== "object") return null;
  return {
    ...session,
    players: new Map((Array.isArray(session.players) ? session.players : [])
      .map(player => [String(player.uid), player])),
    used: new Set((Array.isArray(session.used) ? session.used : []).map(String)),
    history: Array.isArray(session.history) ? session.history.map(String) : []
  };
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

  if (current.players instanceof Map && hydrated.players instanceof Map) {
    const players = current.players;
    players.clear();
    for (const [uid, player] of hydrated.players) players.set(uid, player);
    hydrated.players = players;
  }
  if (current.used instanceof Set && hydrated.used instanceof Set) {
    const used = current.used;
    used.clear();
    for (const phrase of hydrated.used) used.add(phrase);
    hydrated.used = used;
  }
  Object.assign(current, hydrated);
  return current;
}

function invoke(operation, payload = {}) {
  const response = nativeCore.tryNoituServiceOperation(operation, payload);
  if (!response.used) {
    throw new Error("Rust Nối Từ service không khả dụng: " +
      (nativeCore.getNoituServiceDiagnostics().lastError || "native addon chưa được build"));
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

function get(threadId) {
  return Map.prototype.get.call(sessions, String(threadId)) || null;
}

function start(threadId, uid, name, options = {}) {
  const key = String(threadId);
  const randomValue = typeof options.random === "function" ? Number(options.random()) : undefined;
  const current = get(key);
  if (current?.status === "active") return { ok: false, code: "RUNNING", session: current };
  const response = invoke("start", {
    threadId: key,
    ownerId: String(uid),
    ownerName: String(name || "Player"),
    ...(Number.isFinite(randomValue) ? { randomValue } : {}),
    now: Number.isFinite(options.now) ? options.now : Date.now()
  });
  if (!response?.ok || !response.session) return response;
  return { ok: true, session: applySession(key, response.session) };
}

function createSoloSession(threadId, uid, name = "Người chơi", options = {}) {
  const key = String(threadId);
  const randomValue = typeof options.random === "function" ? Number(options.random()) : undefined;
  const response = invoke("solo_create", {
    threadId: key,
    ownerId: String(uid),
    ownerName: String(name || "Người chơi"),
    botUid: "johntran-ai:" + key,
    ...(Number.isFinite(randomValue) ? { randomValue } : {}),
    now: Number.isFinite(options.now) ? options.now : Date.now()
  });
  if (!response?.ok || !response.session) return response;
  return { ok: true, session: applySession(key, response.session) };
}

function join(threadId, uid, name) {
  const key = String(threadId);
  const response = invoke("join", {
    threadId: key,
    uid: String(uid),
    name: String(name || "Player")
  });
  if (response.session) applySession(key, response.session);
  return response.result || response;
}

function leave(threadId, uid) {
  const key = String(threadId);
  const response = invoke("leave", { threadId: key, uid: String(uid) });
  const result = response.result || response;
  if (response.removed || result.empty) Map.prototype.delete.call(sessions, key);
  else if (response.session) applySession(key, response.session);
  return result;
}

function play(threadId, uid, value) {
  const key = String(threadId);
  const response = invoke("play", {
    threadId: key,
    uid: String(uid),
    value: String(value || ""),
    now: Date.now()
  });
  if (response.session) applySession(key, response.session);
  return response.result || response;
}

function pass(threadId, uid) {
  const key = String(threadId);
  const response = invoke("pass", { threadId: key, uid: String(uid) });
  if (response.session) applySession(key, response.session);
  return response.result || response;
}

function stop(threadId) {
  const key = String(threadId);
  const current = get(key);
  const stopped = invoke("stop", { threadId: key });
  if (!stopped) return null;
  const session = applySession(key, stopped) || current;
  Map.prototype.delete.call(sessions, key);
  if (session) session.status = "stopped";
  return session;
}

function update(threadId, patch = {}) {
  const key = String(threadId);
  const session = get(key);
  if (!session) return null;

  // Rust is authoritative: build the candidate snapshot without mutating the
  // compatibility mirror, then apply the committed Rust state in-place.
  const nextSession = {
    ...session,
    ...(patch && typeof patch === "object" ? patch : {})
  };
  const response = invoke("replace", {
    threadId: key,
    session: toWireSession(nextSession)
  });
  if (!response?.session || typeof response.session !== "object") {
    throw new Error("Rust Nối Từ replace returned an invalid session");
  }
  return applySession(key, response.session, session);
}

function beginSoloTurnWithSchedule(threadId, now = Date.now(), durationMs = 60_000) {
  const key = String(threadId);
  const response = invoke("solo_start_turn", { threadId: key, now, durationMs });
  if (response?.session) applySession(key, response.session);
  return response;
}

function beginSoloTurn(threadId, now = Date.now(), durationMs = 60_000) {
  const key = String(threadId);
  const response = invoke("solo_begin_turn", { threadId: key, now, durationMs });
  if (response?.session) applySession(key, response.session);
  return response;
}

function getSoloTurnDeadlines(threadId, token, now = Date.now()) {
  return invoke("solo_turn_deadlines", {
    threadId: String(threadId),
    token: Number(token),
    now: Number.isFinite(Number(now)) ? Number(now) : Date.now()
  });
}

function getSoloExpiryDecision(threadId, token, now = Date.now()) {
  return invoke("solo_expiry_decision", {
    threadId: String(threadId),
    token: Number(token),
    now: Number.isFinite(Number(now)) ? Number(now) : Date.now()
  });
}

function checkSoloTurn(threadId, token, now = Date.now()) {
  const key = String(threadId);
  const session = get(key);
  const legacyEndsAt = session?.soloTurnEndsAt != null &&
    Number.isFinite(Number(session.soloTurnEndsAt))
    ? Number(session.soloTurnEndsAt)
    : undefined;
  return invoke("solo_check_turn", {
    threadId: key,
    token: Number(token),
    now,
    ...(legacyEndsAt !== undefined ? { legacyEndsAt } : {})
  });
}

function claimSoloTurn(threadId, token, now = Date.now()) {
  const key = String(threadId);
  const session = get(key);
  const legacyWrongAttempts = session?.soloWrongAttempts != null &&
    Number.isFinite(Number(session.soloWrongAttempts))
    ? Number(session.soloWrongAttempts)
    : undefined;
  const legacyEndsAt = session?.soloTurnEndsAt != null &&
    Number.isFinite(Number(session.soloTurnEndsAt))
    ? Number(session.soloTurnEndsAt)
    : undefined;
  const response = invoke("solo_claim_turn", {
    threadId: key,
    token: Number(token),
    now,
    ...(legacyWrongAttempts !== undefined ? { legacyWrongAttempts } : {}),
    ...(legacyEndsAt !== undefined ? { legacyEndsAt } : {})
  });
  if (response?.session) applySession(key, response.session);
  return response;
}

function prepareSoloSubmission(threadId, uid, token, value, now = Date.now()) {
  const key = String(threadId);
  const session = get(key);
  const legacyWrongAttempts = session?.soloWrongAttempts != null &&
    Number.isFinite(Number(session.soloWrongAttempts))
    ? Number(session.soloWrongAttempts)
    : undefined;
  const legacyEndsAt = session?.soloTurnEndsAt != null &&
    Number.isFinite(Number(session.soloTurnEndsAt))
    ? Number(session.soloTurnEndsAt)
    : undefined;
  const response = invoke("solo_prepare_submission", {
    threadId: key,
    uid: String(uid || ""),
    token: Number(token),
    value: String(value || ""),
    now: Number.isFinite(Number(now)) ? Number(now) : Date.now(),
    ...(legacyWrongAttempts !== undefined ? { legacyWrongAttempts } : {}),
    ...(legacyEndsAt !== undefined ? { legacyEndsAt } : {})
  });
  if (response?.session) applySession(key, response.session);
  return response;
}

function setSoloProcessing(threadId, processing) {
  const key = String(threadId);
  const session = get(key);
  const legacyWrongAttempts = session?.soloWrongAttempts != null &&
    Number.isFinite(Number(session.soloWrongAttempts))
    ? Number(session.soloWrongAttempts)
    : undefined;
  const legacyEndsAt = session?.soloTurnEndsAt != null &&
    Number.isFinite(Number(session.soloTurnEndsAt))
    ? Number(session.soloTurnEndsAt)
    : undefined;
  const response = invoke("solo_set_processing", {
    threadId: key,
    processing: Boolean(processing),
    ...(legacyWrongAttempts !== undefined ? { legacyWrongAttempts } : {}),
    ...(legacyEndsAt !== undefined ? { legacyEndsAt } : {})
  });
  if (response?.session) applySession(key, response.session);
  return Boolean(response?.ok);
}

function registerSoloMistake(threadId, maxWrong = 3) {
  const key = String(threadId);
  const session = get(key);
  const legacyWrongAttempts = session?.soloWrongAttempts != null &&
    Number.isFinite(Number(session.soloWrongAttempts))
    ? Number(session.soloWrongAttempts)
    : undefined;
  const response = invoke("solo_register_mistake", {
    threadId: key,
    maxWrong,
    ...(legacyWrongAttempts !== undefined ? { legacyWrongAttempts } : {})
  });
  if (response?.session) applySession(key, response.session);
  return response;
}

function finishSolo(threadId, outcome, options = {}) {
  const key = String(threadId);
  const token = Number(options.token);
  const now = Number.isFinite(Number(options.now)) ? Number(options.now) : Date.now();
  const response = invoke("solo_finish", {
    threadId: key,
    outcome: String(outcome || ""),
    maxWrong: Number.isFinite(Number(options.maxWrong)) ? Number(options.maxWrong) : 3,
    now,
    ...(Number.isSafeInteger(token) && token >= 0 ? { token } : {})
  });
  if (!response?.ok || !response.session || typeof response.session !== "object") {
    return response;
  }
  const current = get(key);
  const finishedSession = applySession(key, response.session, current);
  Map.prototype.delete.call(sessions, key);
  return { ...response, session: finishedSession };
}

function rankLeaderboard(rows, mode = "all", month = null) {
  const ranked = invoke("leaderboard", {
    rows: Array.isArray(rows) ? rows : [],
    mode: String(mode || "all"),
    ...(month ? { month: String(month) } : {})
  });
  if (!Array.isArray(ranked)) {
    throw new Error("Rust Noitu leaderboard returned an invalid result");
  }
  return ranked;
}

function addScoreToProfile(data, points = 1, options = {}) {
  const result = invoke("add_score", {
    data: data && typeof data === "object" ? data : {},
    points,
    mode: String(options.mode || ""),
    month: String(options.month || ""),
    move: Boolean(options.move),
    botWin: Boolean(options.botWin)
  });
  if (!result || result.changed !== true ||
      !result.data || typeof result.data !== "object" ||
      !result.profile || typeof result.profile !== "object") {
    throw new Error("Rust Noitu score update returned an invalid result");
  }
  return result;
}

function resetLeaderboardProfile(data, mode = "all") {
  const result = invoke("reset_profile", {
    data: data && typeof data === "object" ? data : {},
    mode: String(mode || "all")
  });
  if (!result || typeof result !== "object" || typeof result.changed !== "boolean") {
    throw new Error("Rust Noitu reset returned an invalid result");
  }
  return result;
}

function getNativeDiagnostics() {
  return nativeCore.getNoituServiceDiagnostics();
}

module.exports = { get, start, createSoloSession, join, leave, play, pass, stop, update, beginSoloTurn, beginSoloTurnWithSchedule, getSoloTurnDeadlines, getSoloExpiryDecision, checkSoloTurn, prepareSoloSubmission, claimSoloTurn, setSoloProcessing, registerSoloMistake, finishSolo, rankLeaderboard, addScoreToProfile, resetLeaderboardProfile, sessions, getNativeDiagnostics };
