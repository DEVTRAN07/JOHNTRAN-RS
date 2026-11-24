"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const room = require("../core/runtime/services/games/noituRoomService");

test("room creation, code join and group isolation", () => {
  const made = room.create("room-group-1", "owner", "Chủ phòng", { code: "A1B2", now: 10 });
  assert.equal(made.ok, true);
  assert.equal(made.room.status, "waiting");
  assert.equal(room.join("another-group", "A1B2", "intruder").code, "WRONG_GROUP");
  const joined = room.join("room-group-1", "A1B2", "player-2", "Người chơi 2");
  assert.equal(joined.ok, true);
  assert.equal(joined.room.players.length, 2);
  assert.equal(room.join("room-group-1", "A1B2", "player-2", "Trùng").code, "ALREADY_JOINED");
  room.finish("room-group-1");
});

test("only owner can start a room and at least two players are required", () => {
  room.create("room-group-2", "owner", "Owner", { code: "B2C3", now: 10 });
  assert.equal(room.start("room-group-2", "owner", { random: () => 0, now: 20 }).code, "NEED_TWO_PLAYERS");
  room.join("room-group-2", "B2C3", "player-2", "Player 2");
  assert.equal(room.start("room-group-2", "player-2").code, "NOT_OWNER");
  const started = room.start("room-group-2", "owner", { random: () => 0, now: 20 });
  assert.equal(started.ok, true);
  assert.equal(started.room.status, "active");
  assert.equal(started.game.players.size, 2);
  assert.equal(started.game.turnUid, "owner");
  room.finish("room-group-2");
});

test("room Nối Từ answers follow player turns and preserve scores", () => {
  room.create("room-group-3", "owner", "Owner", { code: "C3D4", now: 10 });
  room.join("room-group-3", "C3D4", "player-2", "Player 2");
  room.start("room-group-3", "owner", { random: () => 0, now: 20 });
  const first = room.play("room-group-3", "owner", "sinh viên", 21);
  assert.equal(first.ok, true);
  assert.equal(first.nextPlayer.uid, "player-2");
  const wrongTurn = room.play("room-group-3", "owner", "viên chức", 22);
  assert.equal(wrongTurn.code, "NOT_TURN");
  const second = room.play("room-group-3", "player-2", "viên chức", 23);
  assert.equal(second.ok, true);
  assert.equal(second.nextPlayer.uid, "owner");
  assert.equal(room.get("room-group-3").players.get("owner").points, 1);
  room.finish("room-group-3");
});


test("Rust room manager owns room state and preserves the existing service API", t => {
  const diagnostics = room.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ room addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "room-rust-integration";
  const created = room.create(threadId, "owner", "Owner", { code: "RUST", now: 10 });
  assert.equal(created.ok, true);
  assert.equal(room.join(threadId, "RUST", "player-2", "Player 2").ok, true);

  const started = room.start(threadId, "owner", { random: () => 0, now: 20 });
  assert.equal(started.ok, true);
  assert.ok(started.game.players instanceof Map);
  assert.ok(room.get(threadId).players instanceof Map);

  assert.equal(room.play(threadId, "owner", "sinh viên", 21).ok, true);
  assert.equal(room.play(threadId, "player-2", "viên chức", 22).ok, true);
  assert.equal(room.get(threadId).players.get("owner").points, 1);
  assert.equal(room.get(threadId).players.get("player-2").points, 1);

  assert.equal(room.stop(threadId, "not-owner").code, "NOT_OWNER");
  assert.equal(room.stop(threadId, "owner").ok, true);
  assert.equal(room.get(threadId), null);
});

test("room owner can cancel and waiting-room owner can leave safely", () => {
  room.create("room-group-4", "owner", "Owner", { code: "D4E5" });
  room.join("room-group-4", "D4E5", "player-2", "Player 2");
  const left = room.leave("room-group-4", "owner");
  assert.equal(left.ok, true);
  assert.equal(room.get("room-group-4").ownerId, "player-2");
  assert.equal(room.stop("room-group-4", "player-2").ok, true);
  assert.equal(room.get("room-group-4"), null);
});


test("Rust room operations update compatibility indexes without rescanning every room", t => {
  const diagnostics = room.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ room addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const original = nativeCore.tryNoituRoomOperation;
  let listCalls = 0;
  nativeCore.tryNoituRoomOperation = function (operation, payload) {
    if (operation === "list") listCalls++;
    return original.call(this, operation, payload);
  };

  const threadId = "room-index-sync-" + Date.now();
  const code = "IDX" + String(Date.now()).slice(-5);
  try {
    const created = room.create(threadId, "owner", "Owner", { code, now: 10 });
    assert.equal(created.ok, true);
    assert.equal(room.rooms.has(code), true);
    assert.equal(room.groupRooms.get(threadId), code);

    assert.equal(room.join(threadId, code, "player-2", "Player 2").ok, true);
    assert.equal(room.rooms.get(code).players.size, 2);

    assert.equal(room.start(threadId, "owner", { random: () => 0, now: 20 }).ok, true);
    assert.equal(room.rooms.get(code).status, "active");

    assert.equal(room.play(threadId, "owner", "sinh viên", 21).ok, true);
    assert.equal(room.rooms.get(code).status, "active");
    assert.equal(listCalls, 0, "play must not trigger a full room-list serialization");

    assert.equal(room.finish(threadId).status, "finished");
    assert.equal(room.rooms.has(code), false);
    assert.equal(room.groupRooms.has(threadId), false);
    assert.equal(listCalls, 0, "finish must update only the affected group index");
  } finally {
    nativeCore.tryNoituRoomOperation = original;
    room.finish(threadId);
  }
});

test("Rust room get reads the compatibility index before native refresh", t => {
  const diagnostics = room.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ room addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const original = nativeCore.tryNoituRoomOperation;
  let getCalls = 0;
  nativeCore.tryNoituRoomOperation = function (operation, payload) {
    if (operation === "get") getCalls++;
    return original.call(this, operation, payload);
  };

  const threadId = "room-get-cache-" + Date.now();
  const code = "R" + String(Date.now()).slice(-3);
  try {
    const created = room.create(threadId, "owner", "Owner", { code, now: 10 });
    assert.equal(created.ok, true);
    const indexed = room.rooms.get(code);
    assert.ok(indexed);

    assert.equal(room.get(threadId), indexed);
    assert.equal(room.get(threadId), indexed);
    assert.equal(getCalls, 0, "repeated get calls should use the incrementally maintained index");

    const refreshed = room.get(threadId, { refresh: true });
    assert.ok(refreshed);
    assert.equal(getCalls, 1, "explicit refresh should query Rust exactly once");
    assert.equal(room.groupRooms.get(threadId), code);
    assert.equal(room.rooms.get(code).threadId, threadId);

    const afterRefresh = room.get(threadId);
    assert.equal(afterRefresh, room.rooms.get(code));
    assert.equal(getCalls, 1, "the refreshed index should serve subsequent reads");
  } finally {
    nativeCore.tryNoituRoomOperation = original;
    room.finish(threadId);
  }
});

test("Rust room manager generates unique four-character codes when omitted", t => {
  const diagnostics = room.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ room addon is not built or has been explicitly disabled");
    return;
  }

  const suffix = Date.now();
  const firstThread = "room-rust-generated-a-" + suffix;
  const secondThread = "room-rust-generated-b-" + suffix;
  const first = room.create(firstThread, "owner-a", "Owner A", { now: 10 });
  const second = room.create(secondThread, "owner-b", "Owner B", { now: 11 });

  assert.equal(first.ok, true);
  assert.equal(second.ok, true);
  const alphabet = /^[ABCDEFGHJKLMNPQRSTUVWXYZ23456789]{4}$/;
  assert.match(first.room.code, alphabet);
  assert.match(second.room.code, alphabet);
  assert.notEqual(first.room.code, second.room.code);

  room.finish(firstThread);
  room.finish(secondThread);
});
