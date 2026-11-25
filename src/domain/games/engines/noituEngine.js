"use strict";

// Compatibility adapter only. All Nối Từ rules and state transitions run in Rust.
const nativeCore = require("../../../../native");

const START_PHRASES = Object.freeze([
  "học sinh", "bông hoa", "bầu trời", "máy tính", "mặt trời",
  "đường phố", "trường học", "sách vở", "bóng đá", "điện thoại",
  "nước biển", "cây xanh", "cá voi", "mưa rào", "bàn học"
]);

function requireRust(result, operation) {
  if (!result?.used) {
    const diagnostics = nativeCore.getNoituEngineDiagnostics?.() || {};
    throw new Error(
      "Rust Nối Từ engine không khả dụng (" + operation + "): " +
      (diagnostics.lastError || diagnostics.loadError || "native addon chưa được build")
    );
  }
  return result.value;
}

function normalizeSyllable(value) {
  const result = nativeCore.tryNoituNormalizeSyllable(String(value || ""));
  const normalized = requireRust(result, "normalize_syllable");
  if (typeof normalized !== "string") {
    throw new TypeError("Rust Nối Từ trả về kết quả normalize_syllable không hợp lệ");
  }
  return normalized;
}

function normalizePhrase(value) {
  const result = nativeCore.tryNoituNormalizePhrase(String(value || ""));
  const normalized = requireRust(result, "normalize_phrase");
  if (typeof normalized !== "string") {
    throw new TypeError("Rust Nối Từ trả về kết quả normalize_phrase không hợp lệ");
  }
  return normalized;
}

function parsePhrase(value) {
  const parsed = requireRust(
    nativeCore.tryNoituParsePhrase(String(value || "")),
    "parse_phrase"
  );
  if (parsed == null) return null;
  if (typeof parsed.display !== "string" ||
      typeof parsed.normalized !== "string" ||
      typeof parsed.first !== "string" ||
      typeof parsed.last !== "string" ||
      !Array.isArray(parsed.syllables)) {
    throw new TypeError("Rust Nối Từ trả về ParsedNoituPhrase không hợp lệ");
  }
  return parsed;
}

function toRustSession(session) {
  return {
    ...session,
    players: session?.players instanceof Map
      ? Array.from(session.players.values(), player => ({
          uid: String(player.uid),
          name: String(player.name || "Player"),
          points: Number(player.points) || 0
        }))
      : [],
    used: session?.used instanceof Set ? Array.from(session.used, String) : [],
    history: Array.isArray(session?.history) ? session.history.map(String) : []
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

function applyRustSession(session, raw) {
  const updated = fromRustSession(raw);
  if (!updated) return null;

  // Preserve Map/Set identity for callers that hold references to collections.
  if (session?.players instanceof Map && updated.players instanceof Map) {
    const players = session.players;
    players.clear();
    for (const [uid, player] of updated.players) players.set(uid, player);
    updated.players = players;
  }
  if (session?.used instanceof Set && updated.used instanceof Set) {
    const used = session.used;
    used.clear();
    for (const phrase of updated.used) used.add(phrase);
    updated.used = used;
  }
  Object.assign(session, updated);
  return session;
}

function runSessionOperation(operation, session, fields = {}) {
  const payload = { ...fields };
  if (session) payload.session = toRustSession(session);
  const response = requireRust(
    nativeCore.tryNoituSessionOperation(operation, payload),
    operation
  );
  if (response?.session && session) applyRustSession(session, response.session);
  return response?.result || response;
}

function createSession(threadId, ownerId, ownerName = "Player", random, now = Date.now()) {
  const randomValue = typeof random === "function" ? Number(random()) : undefined;
  const response = requireRust(
    nativeCore.tryNoituSessionOperation("create", {
      threadId: String(threadId),
      ownerId: String(ownerId),
      ownerName: String(ownerName || "Player"),
      ...(Number.isFinite(randomValue) ? { randomValue } : {}),
      now
    }),
    "create"
  );
  const session = fromRustSession(response?.session);
  if (!session) throw new Error("Rust Nối Từ không tạo được session hợp lệ");
  return session;
}

function join(session, uid, name = "Player") {
  return runSessionOperation("join", session, {
    uid: String(uid),
    name: String(name || "Player")
  });
}

function leave(session, uid) {
  return runSessionOperation("leave", session, { uid: String(uid) });
}

function play(session, uid, value, now = Date.now()) {
  return runSessionOperation("play", session, {
    uid: String(uid),
    value: String(value || ""),
    now
  });
}

function pass(session, uid) {
  return runSessionOperation("pass", session, { uid: String(uid) });
}

module.exports = {
  START_PHRASES,
  normalizeSyllable,
  normalizePhrase,
  parsePhrase,
  createSession,
  join,
  leave,
  play,
  pass,
  getNativeDiagnostics: nativeCore.getNoituEngineDiagnostics
};
