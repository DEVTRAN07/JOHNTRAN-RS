"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const quick = require("../core/runtime/services/games/noituQuickService");

function skipWhenRustUnavailable(t) {
  const diagnostics = quick.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ Tốc Độ addon is not built or has been explicitly disabled");
    return false;
  }
  return true;
}

test("Rust quick service owns time, score, and Nối Từ game state", t => {
  if (!skipWhenRustUnavailable(t)) return;
  const threadId = "noitu-quick-rust-" + Date.now();
  const started = quick.start(threadId, "p1", "Player 1", { now: 1_000, random: () => 0 });
  assert.equal(started.ok, true);
  const session = quick.get(threadId);
  assert.equal(session, quick.get(threadId), "cached session identity must remain stable");
  assert.equal(session.game.currentPhrase.display, "học sinh");
  assert.equal(quick.remainingMs(session, 1_000), 60_000);
  assert.equal(quick.remainingMs(session, 61_001), 0);

  const correct = quick.submit(threadId, "p1", "sinh viên", 2_000);
  assert.equal(correct.ok, true);
  assert.equal(correct.score, 1);
  assert.equal(correct.remainingMs, 60_000);
  assert.equal(quick.get(threadId), session);
  assert.equal(session.game.moves, 1);
  assert.equal(session.correct, 1);
  assert.equal(session.expiresAt, 62_000);

  const wrong = quick.submit(threadId, "p1", "bàn ghế", 3_000);
  assert.equal(wrong.code, "WRONG_LINK");
  assert.equal(wrong.remainingMs, 54_000);
  assert.equal(session.wrong, 1);
  assert.equal(quick.finish(threadId).status, "finished");
  assert.equal(quick.get(threadId), null);
  // The original API calculates remaining time from the supplied snapshot,
  // even after the live session has been removed from the Rust store.
  assert.equal(quick.remainingMs(session, 3_000), 54_000);
});

test("Rust quick service enforces owner checks and expires stale sessions", t => {
  if (!skipWhenRustUnavailable(t)) return;
  const threadId = "noitu-quick-expire-" + Date.now();
  quick.start(threadId, "p1", "Player 1", { random: () => 0, now: 1_000 });
  assert.equal(quick.submit(threadId, "p2", "sinh viên", 2_000).code, "NOT_PLAYER");
  const expired = quick.submit(threadId, "p1", "sinh viên", 62_000);
  assert.equal(expired.code, "TIME_UP");
  assert.equal(expired.session.status, "finished");
  assert.equal(expired.session.game.status, "finished");
  assert.equal(quick.get(threadId), null);
});

test("Rust quick service supports Map-compatible import, delete, and clear", t => {
  if (!skipWhenRustUnavailable(t)) return;
  const engine = require("../core/games/noituEngine");
  const threadId = "noitu-quick-import-" + Date.now();
  const session = {
    threadId,
    playerId: "p1",
    playerName: "Player",
    status: "active",
    game: engine.createSession(threadId, "p1", "Player", () => 0, 1_000),
    score: 0,
    correct: 0,
    wrong: 0,
    startedAt: 1_000,
    expiresAt: 61_000
  };
  quick.sessions.set(threadId, session);
  assert.equal(quick.get(threadId), session);
  assert.equal(quick.get(threadId).game.players instanceof Map, true);
  quick.sessions.delete(threadId);
  assert.equal(quick.get(threadId), null);
  const first = threadId + "-a";
  const second = threadId + "-b";
  quick.start(first, "p1", "A", { random: () => 0, now: 1_000 });
  quick.start(second, "p2", "B", { random: () => 0, now: 1_000 });
  quick.sessions.clear();
  assert.equal(quick.get(first), null);
  assert.equal(quick.get(second), null);
});

test("Rust quick expiry tickets reject early and stale callbacks after time bonuses", t => {
  if (!skipWhenRustUnavailable(t)) return;
  const threadId = "noitu-quick-expiry-ticket-" + Date.now();
  const started = quick.start(threadId, "p1", "Player 1", { now: 1_000, random: () => 0 });
  assert.equal(started.ok, true);

  const first = quick.scheduleExpiry(threadId, 1_000);
  assert.equal(first.deadlineAt, 61_000);
  assert.equal(quick.expire(threadId, first.deadlineAt, first.token, 60_999), null);

  const correct = quick.submit(threadId, "p1", "sinh viên", 2_000);
  assert.equal(correct.ok, true);
  assert.equal(correct.session.expiresAt, 62_000);
  assert.equal(quick.expire(threadId, first.deadlineAt, first.token, 61_000), null);

  const second = quick.scheduleExpiry(threadId, 2_000);
  assert.equal(second.deadlineAt, 62_000);
  assert.notEqual(second.token, first.token);
  assert.equal(quick.expire(threadId, first.deadlineAt, first.token, 62_000), null);

  const ended = quick.expire(threadId, second.deadlineAt, second.token, 62_000);
  assert.equal(ended.status, "finished");
  assert.equal(ended.game.status, "finished");
  assert.equal(quick.get(threadId), null);
});
