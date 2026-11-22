"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const game = require("../core/runtime/services/games/noituService");

test("Nối Từ service keeps classic sessions in Rust and preserves the legacy session API", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "noitu-service-rust-" + Date.now();
  const originalRandom = Math.random;
  let started;
  try {
    Math.random = () => 0;
    started = game.start(threadId, "owner", "Owner");
  } finally {
    Math.random = originalRandom;
  }
  assert.equal(started.ok, true);
  assert.ok(started.session.players instanceof Map);
  assert.ok(started.session.used instanceof Set);
  assert.equal(game.get(threadId), started.session);

  const joined = game.join(threadId, "guest", "Guest");
  assert.equal(joined.ok, true);
  assert.equal(joined.count, 2);

  const first = game.play(threadId, "owner", "sinh viên");
  assert.equal(first.ok, true);
  assert.equal(first.nextPlayer.uid, "guest");
  assert.equal(game.get(threadId).players.get("owner").points, 1);
  assert.equal(game.get(threadId).moves, 1);

  const passed = game.pass(threadId, "guest");
  assert.equal(passed.ok, true);
  assert.equal(passed.nextPlayer.uid, "owner");

  const left = game.leave(threadId, "guest");
  assert.equal(left.ok, true);
  assert.equal(game.get(threadId).players.has("guest"), false);
  assert.equal(game.get(threadId).ownerId, "owner");

  const session = game.get(threadId);
  session.mode = "solo_bot";
  session.humanUid = "owner";
  game.update(threadId, { mode: "solo_bot", humanUid: "owner" });
  assert.equal(game.get(threadId), session);
  assert.equal(game.get(threadId).humanUid, "owner");

  assert.equal(game.stop(threadId), session);
  assert.equal(game.get(threadId), null);
});

test("Nối Từ service compatibility sessions import, clear, and isolate state", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "noitu-service-import-" + Date.now();
  const engine = require("../core/games/noituEngine");
  const session = engine.createSession(threadId, "p1", "Player", () => 0);
  game.sessions.set(threadId, session);
  assert.equal(game.get(threadId), session);
  assert.equal(game.get(threadId).currentPhrase.display, "học sinh");
  game.sessions.delete(threadId);
  assert.equal(game.get(threadId), null);

  const first = game.start(threadId + "-a", "p1", "A");
  const second = game.start(threadId + "-b", "p2", "B");
  assert.equal(first.ok, true);
  assert.equal(second.ok, true);
  game.sessions.clear();
  assert.equal(game.get(threadId + "-a"), null);
  assert.equal(game.get(threadId + "-b"), null);
});
