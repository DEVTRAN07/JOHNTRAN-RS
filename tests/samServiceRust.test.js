"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const game = require("../core/runtime/services/games/samService");

test("Sâm service delegates room lifecycle and serialization to Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "sam-rust-adapter-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) code = String(10000 + ((Number(code) + 1) % 89999));
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
    id: code,
    gameToken: "sam-rust-token-" + threadId,
    stake: 700,
    now: 1_000
  });
  assert.equal(created.ok, true);
  const room = game.get(threadId);
  assert.equal(room, created.state);
  assert.equal(game.getByCode(code), room);

  const joined = game.join(threadId, code, { uid: "p2", name: "Player 2" });
  assert.equal(joined.ok, true);
  assert.equal(game.get(threadId), room);
  assert.equal(room.players.length, 2);

  room.reservePerPlayer = 175_000;
  room.lockPending = { p1: { amount: 175_000, transactionId: "sam-lock-test" } };
  const saved = game.serialize(room);
  assert.equal(saved.reservePerPlayer, 175_000);
  assert.equal(saved.lockPending.p1.transactionId, "sam-lock-test");

  assert.equal(game.removeRoom(threadId), true);
  const restored = game.restore(saved);
  assert.ok(restored);
  assert.equal(game.get(threadId), restored);
  assert.equal(game.getByCode(code), restored);
  assert.equal(restored.reservePerPlayer, 175_000);
  assert.equal(restored.lockPending.p1.transactionId, "sam-lock-test");
  game.removeRoom(threadId);
});
