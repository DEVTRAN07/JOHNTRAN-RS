"use strict";

const nativeCore = require("../../../../native");

const START_PHRASES = Object.freeze([
  "học sinh", "bông hoa", "bầu trời", "máy tính", "mặt trời",
  "đường phố", "trường học", "sách vở", "bóng đá", "điện thoại",
  "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học"
]);

function normalizeSyllableFallback(value) {
  return String(value || "").toLocaleLowerCase("vi-VN").normalize("NFD")
    .replace(/[\u0300-\u036f]/g, "").replace(/đ/g, "d");
}

function normalizeSyllable(value) {
  const nativeResult = nativeCore.tryNoituNormalizeSyllable(value);
  if (nativeResult.used && typeof nativeResult.value === "string") return nativeResult.value;
  return normalizeSyllableFallback(value);
}

function normalizePhraseFallback(value) {
  return String(value || "").toLocaleLowerCase("vi-VN").normalize("NFC")
    .replace(/[^\p{L}\s]/gu, " ").replace(/\s+/g, " ").trim()
    .split(" ").filter(Boolean).map(normalizeSyllableFallback).join(" ");
}

function normalizePhrase(value) {
  const nativeResult = nativeCore.tryNoituNormalizePhrase(value);
  if (nativeResult.used && typeof nativeResult.value === "string") return nativeResult.value;
  return normalizePhraseFallback(value);
}

function parsePhraseFallback(value) {
  const display = String(value || "").normalize("NFC").toLocaleLowerCase("vi-VN")
    .replace(/[^\p{L}\s]/gu, " ").replace(/\s+/g, " ").trim();
  if (!display) return null;
  const words = display.split(" ");
  if (words.length < 2 || words.length > 4) return null;
  const syllables = words.map(normalizeSyllableFallback);
  if (syllables.some(word => !word || !/^[a-z]+$/.test(word))) return null;
  return {
    display,
    normalized: syllables.join(" "),
    first: syllables[0],
    last: syllables[syllables.length - 1],
    syllables
  };
}

function parsePhrase(value) {
  const nativeResult = nativeCore.tryNoituParsePhrase(value);
  if (nativeResult.used) {
    const phrase = nativeResult.value;
    if (phrase == null) return null;
    if (phrase && typeof phrase.display === "string" &&
        typeof phrase.normalized === "string" &&
        typeof phrase.first === "string" &&
        typeof phrase.last === "string" &&
        Array.isArray(phrase.syllables)) {
      return phrase;
    }
  }
  return parsePhraseFallback(value);
}


function toRustSession(session) {
  return {
    ...session,
    players: session.players instanceof Map
      ? Array.from(session.players.values(), player => ({
          uid: String(player.uid),
          name: String(player.name || "Player"),
          points: Number(player.points) || 0
        }))
      : [],
    used: session.used instanceof Set ? Array.from(session.used, String) : [],
    history: Array.isArray(session.history) ? session.history.map(String) : []
  };
}

function fromRustSession(session) {
  if (!session || typeof session !== "object") return null;
  const players = Array.isArray(session.players) ? session.players : [];
  const used = Array.isArray(session.used) ? session.used : [];
  return {
    ...session,
    players: new Map(players.map(player => [String(player.uid), player])),
    used: new Set(used.map(String)),
    history: Array.isArray(session.history) ? session.history.map(String) : []
  };
}

function callNoituSessionNative(operation, session, fields = {}) {
  if (typeof nativeCore.tryNoituSessionOperation !== "function") {
    return { used: false, value: null };
  }
  const payload = { ...fields };
  if (session) payload.session = toRustSession(session);
  const result = nativeCore.tryNoituSessionOperation(operation, payload);
  if (!result?.used || !result.value?.session) return { used: false, value: null };
  return result;
}

function applyNativeSession(session, response) {
  const updated = fromRustSession(response?.session);
  if (!updated) return null;

  // Services may retain references to these collections (for example,
  // room.players points at game.players). Preserve their identity while
  // applying the Rust snapshot so scores and membership remain observable.
  if (session.players instanceof Map && updated.players instanceof Map) {
    const players = session.players;
    players.clear();
    for (const [uid, player] of updated.players) players.set(uid, player);
    updated.players = players;
  }
  if (session.used instanceof Set && updated.used instanceof Set) {
    const used = session.used;
    used.clear();
    for (const phrase of updated.used) used.add(phrase);
    updated.used = used;
  }

  Object.assign(session, updated);
  return response.result || null;
}

function nextPlayer(session) {
  const players = [...session.players.values()];
  if (!players.length) {
    session.turnUid = null;
    return null;
  }
  const currentIndex = players.findIndex(player => player.uid === session.turnUid);
  const nextIndex = currentIndex < 0 ? 0 : (currentIndex + 1) % players.length;
  const player = players[nextIndex];
  session.turnUid = player.uid;
  return player;
}

function createSession(threadId, ownerId, ownerName = "Player", random, now = Date.now()) {
  const randomValue = typeof random === "function" ? Number(random()) : undefined;
  const uid = String(ownerId);
  const name = String(ownerName || "Player");
  const nativeResult = callNoituSessionNative("create", null, {
    threadId: String(threadId),
    ownerId: uid,
    ownerName: name,
    ...(Number.isFinite(randomValue) ? { randomValue } : {}),
    now
  });
  if (nativeResult.used) {
    const session = fromRustSession(nativeResult.value.session);
    if (session) return session;
  }

  const fallbackSample = Number.isFinite(randomValue) ? randomValue : Math.random();
  const fallbackIndex = Math.min(START_PHRASES.length - 1, Math.max(0, Math.floor(fallbackSample * START_PHRASES.length)));
  const currentPhrase = parsePhrase(START_PHRASES[fallbackIndex]);
  return {
    threadId: String(threadId),
    ownerId: uid,
    ownerName: name,
    players: new Map([[uid, { uid, name, points: 0 }]]),
    turnUid: uid,
    currentPhrase,
    used: new Set([currentPhrase.normalized]),
    history: [currentPhrase.display],
    moves: 0,
    startedAt: now,
    lastMoveAt: now,
    status: "active"
  };
}

function join(session, uid, name = "Player") {
  if (session) {
    const nativeResult = callNoituSessionNative("join", session, {
      uid: String(uid),
      name: String(name || "Player")
    });
    if (nativeResult.used) return applyNativeSession(session, nativeResult.value);
  }
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  const key = String(uid);
  if (session.players.has(key)) return { ok: false, code: "ALREADY_JOINED" };
  const player = { uid: key, name: String(name || "Player"), points: 0 };
  session.players.set(key, player);
  return { ok: true, count: session.players.size, player };
}

function leave(session, uid) {
  if (session) {
    const nativeResult = callNoituSessionNative("leave", session, { uid: String(uid) });
    if (nativeResult.used) return applyNativeSession(session, nativeResult.value);
  }
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  const key = String(uid);
  const player = session.players.get(key);
  if (!player) return { ok: false, code: "NOT_JOINED" };
  const ordered = [...session.players.keys()];
  const currentIndex = ordered.indexOf(key);
  session.players.delete(key);
  if (session.ownerId === key) {
    const successor = ordered.slice(currentIndex + 1).find(id => session.players.has(id));
    session.ownerId = successor || session.players.keys().next().value || null;
    session.ownerName = session.players.get(session.ownerId)?.name || "";
  }
  if (session.turnUid === key) {
    const successor = ordered.slice(currentIndex + 1).find(id => session.players.has(id));
    session.turnUid = successor || session.players.keys().next().value || null;
  }
  return { ok: true, empty: session.players.size === 0, player, nextPlayer: session.players.get(session.turnUid) || null };
}

function play(session, uid, value, now = Date.now()) {
  if (session) {
    const nativeResult = callNoituSessionNative("play", session, {
      uid: String(uid),
      value: String(value || ""),
      now
    });
    if (nativeResult.used) return applyNativeSession(session, nativeResult.value);
  }
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  const key = String(uid);
  if (!session.players.has(key)) return { ok: false, code: "NOT_JOINED" };
  if (session.turnUid !== key) return { ok: false, code: "NOT_TURN", currentUid: session.turnUid };
  const phrase = parsePhrase(value);
  if (!phrase) return { ok: false, code: "INVALID_PHRASE" };
  const expected = session.currentPhrase.last;
  if (phrase.first !== expected) return { ok: false, code: "WRONG_LINK", expected };
  if (session.used.has(phrase.normalized)) return { ok: false, code: "DUPLICATE" };
  session.currentPhrase = phrase;
  session.used.add(phrase.normalized);
  session.history.push(phrase.display);
  if (session.history.length > 100) session.history.shift();
  session.moves += 1;
  session.lastMoveAt = now;
  const player = session.players.get(key);
  player.points += 1;
  const next = nextPlayer(session);
  return { ok: true, phrase, points: player.points, moves: session.moves, nextPlayer: next };
}

function pass(session, uid) {
  if (session) {
    const nativeResult = callNoituSessionNative("pass", session, { uid: String(uid) });
    if (nativeResult.used) return applyNativeSession(session, nativeResult.value);
  }
  if (!session || session.status !== "active") return { ok: false, code: "NO_GAME" };
  const key = String(uid);
  if (!session.players.has(key)) return { ok: false, code: "NOT_JOINED" };
  if (session.turnUid !== key) return { ok: false, code: "NOT_TURN", currentUid: session.turnUid };
  return { ok: true, nextPlayer: nextPlayer(session) };
}

module.exports = { START_PHRASES, normalizeSyllable, normalizePhrase, parsePhrase, createSession, join, leave, play, pass, getNativeDiagnostics: nativeCore.getNoituEngineDiagnostics, __test: { normalizeSyllableFallback, normalizePhraseFallback, parsePhraseFallback } };
