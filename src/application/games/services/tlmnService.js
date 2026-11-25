"use strict";

// Rust owns Tiến Lên room state, rules, settlement and timeout validation.
// Card metadata and Canvas rendering stay in the existing UI modules.
const nativeCore = require("../../../../native");
const diagnostics = nativeCore.getTlmnServiceDiagnostics?.() || { active: false };
if (!diagnostics.active) {
  throw new Error(
    "Rust Tiến Lên service bắt buộc phải được build và kích hoạt: " +
    (diagnostics.lastError || diagnostics.loadError || "native addon chưa hoạt động")
  );
}

const roomsByGroup = new Map();
const roomsByCode = new Map();
const legacy = {
  roomsByGroup,
  roomsByCode,
  MOVE_TIMEOUT_MS: 60_000,
  LOBBY_TIMEOUT_MS: 60_000,
  removeRoom(threadId) {
    const key = String(threadId || "");
    const room = roomsByGroup.get(key) || null;
    if (room) {
      roomsByGroup.delete(key);
      const code = String(room.id || "");
      if (code) roomsByCode.delete(code);
    }
    return room;
  }
};

const adapter = require("./tlmnRustAdapter").createTlmnRustAdapter(legacy, nativeCore);
module.exports = {
  MIN_PLAYERS: 2,
  MAX_PLAYERS: 4,
  LOBBY_TIMEOUT_MS: legacy.LOBBY_TIMEOUT_MS,
  MOVE_TIMEOUT_MS: legacy.MOVE_TIMEOUT_MS,
  ...adapter
};
