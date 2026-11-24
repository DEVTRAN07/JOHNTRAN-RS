"use strict";

const engine = require("../../../domain/games/engines/noituEngine");

const nativeCore = require("../../../../native");

if (nativeCore.getNoituRoomDiagnostics().active) {
  const MAX_PLAYERS = 8;
  const rooms = new Map();
  const groupRooms = new Map();

  function reviveGame(game) {
    if (!game || typeof game !== "object") return null;
    const players = game.players instanceof Map
      ? [...game.players.values()]
      : Array.isArray(game.players) ? game.players : [];
    const used = game.used instanceof Set
      ? [...game.used]
      : Array.isArray(game.used) ? game.used : [];
    return {
      ...game,
      players: new Map(players.map(player => [String(player.uid), player])),
      used: new Set(used.map(String)),
      history: Array.isArray(game.history) ? game.history.map(String) : []
    };
  }

  function hydrateRoom(room) {
    if (!room || typeof room !== "object") return null;
    const players = Array.isArray(room.players) ? room.players : [];
    return {
      ...room,
      players: new Map(players.map(player => [String(player.uid), player])),
      game: reviveGame(room.game)
    };
  }

  function publicRoom(room) {
    if (!room || typeof room !== "object") return null;
    const players = Array.isArray(room.players)
      ? room.players.map(player => ({ ...player }))
      : room.players instanceof Map
        ? [...room.players.values()].map(player => ({ ...player }))
        : [];
    return {
      ...room,
      players,
      game: reviveGame(room.game),
      maxPlayers: MAX_PLAYERS
    };
  }

  function removeCompatibilityRoom(threadId, code = "") {
    const key = String(threadId || "");
    const indexedCode = String(code || groupRooms.get(key) || "");
    if (indexedCode) rooms.delete(indexedCode);
    if (key && (!code || groupRooms.get(key) === indexedCode)) {
      groupRooms.delete(key);
    }
  }

  function indexCompatibilityRoom(rawRoom) {
    const room = hydrateRoom(rawRoom);
    if (!room?.threadId || !room?.code || room.status === "finished") {
      if (rawRoom?.threadId != null) {
        removeCompatibilityRoom(rawRoom.threadId, rawRoom.code);
      }
      return null;
    }

    const threadId = String(room.threadId);
    const code = String(room.code);
    const previousCode = groupRooms.get(threadId);
    if (previousCode && previousCode !== code) rooms.delete(previousCode);
    rooms.set(code, room);
    groupRooms.set(threadId, code);
    return room;
  }

  function refreshCompatibilityMaps() {
    const result = nativeCore.tryNoituRoomOperation("list", {});
    if (!result.used || !Array.isArray(result.value)) return;
    rooms.clear();
    groupRooms.clear();
    for (const raw of result.value) indexCompatibilityRoom(raw);
  }

  function syncCompatibilityMaps(operation, payload, value) {
    if (operation === "list") {
      if (!Array.isArray(value)) return;
      rooms.clear();
      groupRooms.clear();
      for (const raw of value) indexCompatibilityRoom(raw);
      return;
    }

    const nestedRoom = value && typeof value === "object" &&
      value.room && typeof value.room === "object"
      ? value.room
      : null;
    const directRoom = value && typeof value === "object" &&
      value.threadId != null && value.code != null
      ? value
      : null;
    const room = nestedRoom || directRoom;
    const threadId = String(
      room?.threadId ?? payload?.threadId ?? value?.threadId ?? ""
    );

    if (room) {
      if (room.status === "finished" || value?.gameOver === true ||
          value?.removed === true || value?.empty === true) {
        removeCompatibilityRoom(threadId, room.code);
      } else {
        indexCompatibilityRoom(room);
      }
      return;
    }

    if ((operation === "get" && value == null) ||
        operation === "finish" ||
        (operation === "stop" && value?.ok === true) ||
        (operation === "leave" && (value?.gameOver === true ||
          value?.empty === true || value?.room === null))) {
      removeCompatibilityRoom(threadId);
    }
  }

  function execute(operation, payload = {}) {
    const result = nativeCore.tryNoituRoomOperation(operation, payload);
    if (!result.used) {
      throw new Error("Rust Nối Từ room manager không khả dụng: " +
        (nativeCore.getNoituRoomDiagnostics().lastError || "addon chưa được build"));
    }
    syncCompatibilityMaps(operation, payload, result.value);
    return result.value;
  }

  function snapshot(room) {
    return publicRoom(room);
  }

  function get(threadId, options = {}) {
    const key = String(threadId || "");
    if (!key) return null;
    if (options?.refresh !== true) {
      const code = groupRooms.get(key);
      const cached = code ? rooms.get(code) : null;
      if (cached) return cached;
    }
    return hydrateRoom(execute("get", { threadId: key }));
  }

  function create(threadId, uid, name = "Người chơi", options = {}) {
    const result = execute("create", {
      threadId: String(threadId),
      uid: String(uid),
      name: String(name || "Người chơi"),
      code: String(options.code || "").trim().toUpperCase(),
      now: Number.isFinite(options.now) ? options.now : Date.now()
    });
    return result && typeof result === "object" && "room" in result
      ? { ...result, room: publicRoom(result.room) }
      : result;
  }

  function join(threadId, code, uid, name = "Người chơi") {
    const result = execute("join", {
      threadId: String(threadId),
      code: String(code || "").trim().toUpperCase(),
      uid: String(uid),
      name: String(name || "Người chơi")
    });
    return result && typeof result === "object" && "room" in result
      ? { ...result, room: publicRoom(result.room) }
      : result;
  }

  function start(threadId, uid, options = {}) {
    const randomValue = typeof options.random === "function" ? Number(options.random()) : undefined;
    const started = execute("start", {
      threadId: String(threadId),
      uid: String(uid),
      ...(Number.isFinite(randomValue) ? { randomValue } : {}),
      now: Number.isFinite(options.now) ? options.now : Date.now()
    });
    if (!started || typeof started !== "object") return started;
    return {
      ...started,
      room: publicRoom(started.room),
      game: reviveGame(started.game)
    };
  }

  function play(threadId, uid, value, now = Date.now()) {
    const result = execute("play", {
      threadId: String(threadId),
      uid: String(uid),
      value: String(value || ""),
      now
    });
    return result && typeof result === "object"
      ? { ...result, room: publicRoom(result.room) }
      : result;
  }

  function pass(threadId, uid) {
    const result = execute("pass", { threadId: String(threadId), uid: String(uid) });
    return result && typeof result === "object"
      ? { ...result, room: publicRoom(result.room) }
      : result;
  }

  function leave(threadId, uid) {
    const result = execute("leave", { threadId: String(threadId), uid: String(uid) });
    return result && typeof result === "object"
      ? { ...result, room: publicRoom(result.room) }
      : result;
  }

  function finish(threadId) {
    return publicRoom(execute("finish", { threadId: String(threadId) }));
  }

  function stop(threadId, uid) {
    const result = execute("stop", { threadId: String(threadId), uid: String(uid) });
    return result && typeof result === "object"
      ? { ...result, room: publicRoom(result.room) }
      : result;
  }

  refreshCompatibilityMaps();
  module.exports = {
    MAX_PLAYERS,
    get,
    snapshot,
    create,
    join,
    start,
    play,
    pass,
    leave,
    finish,
    stop,
    rooms,
    groupRooms,
    getNativeDiagnostics: nativeCore.getNoituRoomDiagnostics
  };
} else {


const crypto = require("node:crypto");
const rooms = new Map();
const groupRooms = new Map();
const MAX_PLAYERS = 8;
const CODE_CHARS = "ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

function makeCode() {
  let code;
  do {
    const bytes = crypto.randomBytes(4);
    code = Array.from(bytes, byte => CODE_CHARS[byte % CODE_CHARS.length]).join("");
  } while (rooms.has(code));
  return code;
}

function get(threadId) {
  const code = groupRooms.get(String(threadId));
  return code ? rooms.get(code) || null : null;
}

function snapshot(room) {
  if (!room) return null;
  return {
    code: room.code,
    threadId: room.threadId,
    ownerId: room.ownerId,
    ownerName: room.ownerName,
    status: room.status,
    players: [...room.players.values()].map(player => ({ ...player })),
    game: room.game || null,
    createdAt: room.createdAt,
    startedAt: room.startedAt || null,
    maxPlayers: MAX_PLAYERS
  };
}

function create(threadId, uid, name = "Người chơi", options = {}) {
  const groupId = String(threadId);
  const ownerId = String(uid);
  if (!groupId || !ownerId) return { ok: false, code: "INVALID_INPUT" };
  const existing = get(groupId);
  if (existing && existing.status !== "finished") {
    return { ok: false, code: "ROOM_EXISTS", room: snapshot(existing) };
  }

  const code = String(options.code || makeCode()).toUpperCase();
  if (rooms.has(code)) return { ok: false, code: "CODE_COLLISION" };
  const owner = { uid: ownerId, name: String(name || "Người chơi"), points: 0 };
  const room = {
    code,
    threadId: groupId,
    ownerId,
    ownerName: owner.name,
    status: "waiting",
    players: new Map([[ownerId, owner]]),
    game: null,
    createdAt: Number.isFinite(options.now) ? options.now : Date.now(),
    startedAt: null
  };
  rooms.set(code, room);
  groupRooms.set(groupId, code);
  return { ok: true, room: snapshot(room) };
}

function join(threadId, code, uid, name = "Người chơi") {
  const room = rooms.get(String(code || "").trim().toUpperCase());
  if (!room) return { ok: false, code: "ROOM_NOT_FOUND" };
  if (room.threadId !== String(threadId)) return { ok: false, code: "WRONG_GROUP" };
  if (room.status !== "waiting") return { ok: false, code: "NOT_WAITING" };
  const playerId = String(uid);
  if (room.players.has(playerId)) return { ok: false, code: "ALREADY_JOINED", room: snapshot(room) };
  if (room.players.size >= MAX_PLAYERS) return { ok: false, code: "FULL" };
  const player = { uid: playerId, name: String(name || "Người chơi"), points: 0 };
  room.players.set(playerId, player);
  return { ok: true, player: { ...player }, room: snapshot(room) };
}

function start(threadId, uid, options = {}) {
  const room = get(threadId);
  if (!room) return { ok: false, code: "NO_ROOM" };
  if (room.status !== "waiting") return { ok: false, code: "NOT_WAITING", room: snapshot(room) };
  if (room.ownerId !== String(uid)) return { ok: false, code: "NOT_OWNER" };
  if (room.players.size < 2) return { ok: false, code: "NEED_TWO_PLAYERS", room: snapshot(room) };

  const now = Number.isFinite(options.now) ? options.now : Date.now();
  const game = engine.createSession(room.threadId, room.ownerId, room.ownerName, options.random, now);
  for (const player of room.players.values()) {
    if (player.uid !== room.ownerId) engine.join(game, player.uid, player.name);
  }
  room.game = game;
  room.players = game.players;
  room.status = "active";
  room.startedAt = now;
  return { ok: true, room: snapshot(room), game };
}

function play(threadId, uid, value, now = Date.now()) {
  const room = get(threadId);
  if (!room || room.status !== "active" || !room.game) return { ok: false, code: "NO_GAME" };
  const result = engine.play(room.game, String(uid), value, now);
  return { ...result, room: snapshot(room) };
}

function pass(threadId, uid) {
  const room = get(threadId);
  if (!room || room.status !== "active" || !room.game) return { ok: false, code: "NO_GAME" };
  const result = engine.pass(room.game, String(uid));
  return { ...result, room: snapshot(room) };
}

function leave(threadId, uid) {
  const room = get(threadId);
  if (!room) return { ok: false, code: "NO_ROOM" };
  const playerId = String(uid);
  if (room.status === "waiting") {
    const player = room.players.get(playerId);
    if (!player) return { ok: false, code: "NOT_PLAYER" };
    room.players.delete(playerId);
    if (room.ownerId === playerId) {
      const successor = room.players.values().next().value;
      room.ownerId = successor?.uid || null;
      room.ownerName = successor?.name || "";
    }
    if (!room.players.size) {
      finish(threadId);
      return { ok: true, player, empty: true, room: null };
    }
    return { ok: true, player, room: snapshot(room) };
  }

  if (room.status === "active") {
    const result = engine.leave(room.game, playerId);
    if (!result.ok) return result;
    if (result.empty || room.game.players.size < 2) {
      const ended = snapshot(room);
      finish(threadId);
      return { ok: true, player: result.player, gameOver: true, room: ended };
    }
    room.ownerId = room.game.ownerId;
    room.ownerName = room.game.ownerName;
    return { ok: true, player: result.player, room: snapshot(room) };
  }
  return { ok: false, code: "NOT_WAITING" };
}

function finish(threadId) {
  const room = get(threadId);
  if (!room) return null;
  room.status = "finished";
  if (room.game) room.game.status = "finished";
  rooms.delete(room.code);
  groupRooms.delete(room.threadId);
  return snapshot(room);
}

function stop(threadId, uid) {
  const room = get(threadId);
  if (!room) return { ok: false, code: "NO_ROOM" };
  if (room.ownerId !== String(uid)) return { ok: false, code: "NOT_OWNER" };
  return { ok: true, room: finish(threadId) };
}

module.exports = {
  MAX_PLAYERS,
  get,
  snapshot,
  create,
  join,
  start,
  play,
  pass,
  leave,
  finish,
  stop,
  rooms,
  groupRooms
};

}
