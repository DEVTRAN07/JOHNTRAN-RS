"use strict";


const nativeCore = require("../../../../native");

const rustDiagnostics = nativeCore.getNoituRoomDiagnostics();
if (!rustDiagnostics.active) {
  throw new Error(
    "Rust game service bắt buộc phải được build và kích hoạt: " +
    (rustDiagnostics.lastError || rustDiagnostics.loadError || "native addon chưa hoạt động")
  );
}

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
