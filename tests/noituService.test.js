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
  const started = game.start(threadId, "owner", "Owner", { random: () => 0 });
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

test("Rust Nối Từ adapter keeps the cached session unchanged when replace fails", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const originalOperation = nativeCore.tryNoituServiceOperation;
  const threadId = "noitu-replace-failure-" + Date.now();
  const started = game.start(threadId, "owner", "Owner", { random: () => 0 });
  const session = started.session;

  nativeCore.tryNoituServiceOperation = (operation, payload) => {
    if (operation === "replace") return { used: true, value: { ok: true } };
    return originalOperation(operation, payload);
  };

  try {
    assert.throws(
      () => game.update(threadId, { mode: "solo_bot", soloWrongAttempts: 2 }),
      /invalid session/
    );
    assert.equal(session.mode, undefined);
    assert.equal(session.soloWrongAttempts, undefined);
    assert.equal(game.get(threadId), session);
  } finally {
    nativeCore.tryNoituServiceOperation = originalOperation;
    game.stop(threadId);
  }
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


test("Rust Nối Từ service owns Solo turn deadlines, stale timer tokens, processing and mistakes", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "noitu-solo-rust-" + Date.now();
  const started = game.start(threadId, "human", "Human", { random: () => 0, now: 100 });
  assert.equal(started.ok, true);
  game.join(threadId, "johntran-ai:" + threadId, "JOHNTRAN AI");
  game.update(threadId, {
    mode: "solo_bot",
    humanUid: "human",
    soloWrongAttempts: 0,
    soloTurnToken: 0,
    processing: false
  });

  const first = game.beginSoloTurnWithSchedule(threadId, 1_000, 60_000);
  assert.equal(first.ok, true);
  assert.equal(first.token, 1);
  assert.equal(first.endsAt, 61_000);
  assert.equal(game.checkSoloTurn(threadId, 1, 60_999).remainingMs, 1);
  assert.deepEqual(first.stages.map(stage => stage.stage), ["sleepy", "afraid", "expiry"]);
  assert.deepEqual(first.stages.map(stage => stage.deadlineAt), [31_000, 51_000, 61_000]);

  const stages = game.getSoloTurnDeadlines(threadId, 1, 1_000);
  assert.equal(stages.ok, true);
  assert.deepEqual(stages.stages.map(stage => stage.stage), ["sleepy", "afraid", "expiry"]);
  assert.deepEqual(stages.stages.map(stage => stage.deadlineAt), [31_000, 51_000, 61_000]);
  const staleStages = game.getSoloTurnDeadlines(threadId, 0, 1_000);
  assert.equal(staleStages.ok, false);
  assert.equal(staleStages.code, "STALE_TURN");

  // The adapter must retain older callers that still mutate the session object directly.
  const legacySession = game.get(threadId);
  legacySession.soloWrongAttempts = 2;
  legacySession.soloTurnEndsAt = 60_500;
  assert.equal(game.setSoloProcessing(threadId, true), true);
  assert.equal(game.get(threadId).soloWrongAttempts, 2);
  assert.equal(game.checkSoloTurn(threadId, 1, 61_000).processing, true);
  assert.equal(game.checkSoloTurn(threadId, 1, 60_000).remainingMs, 1_000, "Rust deadline remains authoritative after it is created");
  const processingDecision = game.getSoloExpiryDecision(threadId, 1, 61_000);
  assert.equal(processingDecision.action, "retry");
  assert.equal(processingDecision.retryAfterMs, 250);
  assert.equal(game.setSoloProcessing(threadId, false), true);
  const expiredDecision = game.getSoloExpiryDecision(threadId, 1, 61_000);
  assert.equal(expiredDecision.action, "expire");

  const second = game.beginSoloTurn(threadId, 2_000, 60_000);
  assert.equal(second.token, 2);
  assert.equal(game.checkSoloTurn(threadId, 1, 2_001).current, false);
  assert.equal(game.checkSoloTurn(threadId, 2, 61_999).expired, false);
  assert.equal(game.checkSoloTurn(threadId, 2, 62_000).expired, true);

  game.update(threadId, { soloWrongAttempts: 0 });
  const mistakes = [1, 2, 3].map(() => game.registerSoloMistake(threadId, 3));
  assert.deepEqual(mistakes.map(item => item.wrongAttempts), [1, 2, 3]);
  assert.deepEqual(mistakes.map(item => item.lost), [false, false, true]);
  assert.equal(game.get(threadId).soloWrongAttempts, 3);

  game.stop(threadId);
  assert.equal(game.get(threadId), null);
});


test("Rust Nối Từ claims a Solo turn atomically and rejects duplicate claims", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "noitu-solo-claim-" + Date.now();
  const created = game.createSoloSession(threadId, "human", "Human", { random: () => 0, now: 100 });
  assert.equal(created.ok, true);
  const turn = game.beginSoloTurnWithSchedule(threadId, 100, 60_000);
  assert.equal(turn.ok, true);
  const first = game.claimSoloTurn(threadId, turn.token, 101);
  assert.equal(first.current, true);
  assert.equal(first.claimed, true);
  assert.equal(first.processing, true);
  const duplicate = game.claimSoloTurn(threadId, turn.token, 102);
  assert.equal(duplicate.current, true);
  assert.equal(duplicate.claimed, false);
  assert.equal(duplicate.processing, true);
  const stale = game.claimSoloTurn(threadId, turn.token - 1, 102);
  assert.equal(stale.current, false);
  assert.equal(stale.claimed, false);
  game.setSoloProcessing(threadId, false);
  const expired = game.claimSoloTurn(threadId, turn.token, 60_100);
  assert.equal(expired.current, true);
  assert.equal(expired.expired, true);
  assert.equal(expired.claimed, false);
  game.stop(threadId);
});



test("Rust Nối Từ validates and atomically claims a Solo phrase in one service operation", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "noitu-solo-prepare-" + Date.now();
  const created = game.createSoloSession(threadId, "human", "Human", { random: () => 0, now: 100 });
  assert.equal(created.ok, true);
  const turn = game.beginSoloTurn(threadId, 1_000, 60_000);
  assert.equal(turn.token, 1);

  const invalid = game.prepareSoloSubmission(threadId, "human", turn.token, "sinh", 1_001);
  assert.equal(invalid.code, "INVALID_PHRASE");
  assert.equal(invalid.current, true);
  assert.equal(invalid.claimed, false);

  const wrongUid = game.prepareSoloSubmission(threadId, "other", turn.token, "sinh viên", 1_001);
  assert.equal(wrongUid.code, "NOT_TURN");

  const wrongLink = game.prepareSoloSubmission(threadId, "human", turn.token, "hoa hồng", 1_001);
  assert.equal(wrongLink.code, "WRONG_LINK");
  assert.equal(wrongLink.expected, "sinh");

  const session = game.get(threadId);
  const nextUsed = new Set(session.used);
  nextUsed.add("sinh vien");
  game.update(threadId, { used: nextUsed });
  const duplicate = game.prepareSoloSubmission(threadId, "human", turn.token, "sinh viên", 1_001);
  assert.equal(duplicate.code, "DUPLICATE");

  const restoredUsed = new Set(game.get(threadId).used);
  restoredUsed.delete("sinh vien");
  game.update(threadId, { used: restoredUsed });
  const valid = game.prepareSoloSubmission(threadId, "human", turn.token, "sinh viên", 1_001);
  assert.equal(valid.claimed, true);
  assert.equal(valid.processing, true);
  assert.equal(valid.phrase.normalized, "sinh vien");
  assert.equal(game.get(threadId).processing, true);

  const racing = game.prepareSoloSubmission(threadId, "human", turn.token, "sinh viên", 1_002);
  assert.equal(racing.code, "PROCESSING");
  assert.equal(racing.claimed, false);

  const nextTurn = game.beginSoloTurn(threadId, 2_000, 10_000);
  assert.equal(nextTurn.token, 2);
  const stale = game.prepareSoloSubmission(threadId, "human", turn.token, "sinh viên", 2_001);
  assert.equal(stale.code, "STALE_TURN");
  const expired = game.prepareSoloSubmission(threadId, "human", nextTurn.token, "sinh viên", 12_000);
  assert.equal(expired.expired, true);
  assert.equal(expired.claimed, false);

  game.stop(threadId);
});


test("Rust Nối Từ service creates the complete Solo session and rejects duplicate starts", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "noitu-solo-create-" + Date.now();
  const created = game.createSoloSession(threadId, "human", "Human", { random: () => 0, now: 500 });
  assert.equal(created.ok, true);
  const session = created.session;
  assert.equal(game.get(threadId), session);
  assert.equal(session.mode, "solo_bot");
  assert.equal(session.humanUid, "human");
  assert.equal(session.botUid, "johntran-ai:" + threadId);
  assert.equal(session.turnUid, "human");
  assert.equal(session.currentPhrase.display, "học sinh");
  assert.deepEqual([...session.players.keys()], ["human", "johntran-ai:" + threadId]);
  assert.equal(session.players.get("johntran-ai:" + threadId).name, "JOHNTRAN AI");
  assert.deepEqual([...session.used], ["hoc sinh"]);
  assert.deepEqual(session.history, ["học sinh"]);
  assert.equal(session.soloWrongAttempts, 0);
  assert.equal(session.soloTurnToken, 0);
  assert.equal(session.processing, false);
  const unscheduledTurn = game.checkSoloTurn(threadId, 0, 600);
  assert.equal(unscheduledTurn.current, true);
  assert.equal(unscheduledTurn.expired, false, "null deadline means the host has not scheduled a Solo timer yet");

  const duplicate = game.createSoloSession(threadId, "another-human", "Other", { random: () => 0 });
  assert.equal(duplicate.ok, false);
  assert.equal(duplicate.code, "RUNNING");
  assert.equal(game.get(threadId), session);

  game.stop(threadId);
  assert.equal(game.get(threadId), null);
});


test("Rust Nối Từ solo finish owns loss, timeout, token checks and session removal", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Nối Từ service addon is not built or has been explicitly disabled");
    return;
  }

  const lossId = "noitu-solo-finish-loss-" + Date.now();
  const lost = game.createSoloSession(lossId, "human", "Human", { random: () => 0, now: 100 });
  assert.equal(lost.ok, true);
  const premature = game.finishSolo(lossId, "loss", { now: 200 });
  assert.equal(premature.ok, false);
  assert.equal(premature.code, "NOT_LOST");
  [1, 2, 3].forEach(() => game.registerSoloMistake(lossId, 3));
  const loss = game.finishSolo(lossId, "loss", { now: 300 });
  assert.equal(loss.ok, true);
  assert.equal(loss.outcome, "loss");
  assert.equal(loss.session.soloFinished, true);
  assert.equal(game.get(lossId), null);

  const timeoutId = "noitu-solo-finish-timeout-" + Date.now();
  const timed = game.createSoloSession(timeoutId, "human", "Human", { random: () => 0, now: 100 });
  assert.equal(timed.ok, true);
  const turn = game.beginSoloTurnWithSchedule(timeoutId, 1_000, 1_000);
  const stale = game.finishSolo(timeoutId, "timeout", { token: turn.token - 1, now: 2_000 });
  assert.equal(stale.code, "STALE_TURN");
  const early = game.finishSolo(timeoutId, "timeout", { token: turn.token, now: 1_999 });
  assert.equal(early.code, "TURN_NOT_EXPIRED");
  game.setSoloProcessing(timeoutId, true);
  const processing = game.finishSolo(timeoutId, "timeout", { token: turn.token, now: 2_000 });
  assert.equal(processing.code, "PROCESSING");
  game.setSoloProcessing(timeoutId, false);
  const timeout = game.finishSolo(timeoutId, "timeout", { token: turn.token, now: 2_000 });
  assert.equal(timeout.ok, true);
  assert.equal(timeout.outcome, "timeout");
  assert.equal(timeout.session.soloOutcome, "timeout");
  assert.equal(game.get(timeoutId), null);
});
