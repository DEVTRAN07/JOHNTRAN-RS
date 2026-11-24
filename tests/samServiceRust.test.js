"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const game = require("../core/runtime/services/games/samService");

test("Sâm Rust turn timer rejects an old callback after the same player regains the turn", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "sam-rust-stale-turn-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) {
    code = String(10000 + ((Number(code) + 1) % 89999));
  }
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
    id: code,
    gameToken: "sam-rust-turn-token-" + threadId,
    now: Date.now()
  });
  assert.equal(created.ok, true);
  assert.equal(game.join(threadId, code, { uid: "p2", name: "Player 2" }).ok, true);
  let randomState = 0x51a7c0de;
  const deterministicRandom = () => {
    randomState = (Math.imul(randomState, 1_664_525) + 1_013_904_223) >>> 0;
    return randomState / 0x1_0000_0000;
  };
  assert.equal(game.start(threadId, "p1", deterministicRandom).ok, true);
  const room = game.get(threadId);
  assert.equal(room.status, "playing");

  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  const scheduled = [];
  global.setTimeout = (callback, delay) => {
    const timer = { callback, delay, cleared: false, unref() {} };
    scheduled.push(timer);
    return timer;
  };
  global.clearTimeout = timer => { if (timer) timer.cleared = true; };
  let callbackCount = 0;
  try {
    assert.equal(game.watchTurn(threadId, () => { callbackCount++; }), true);
    const staleTimer = scheduled.at(-1);
    const snapshot = game.serialize(room);
    const staleTicket = {
      roomId: String(snapshot.id),
      gameToken: String(snapshot.gameToken),
      turnVersion: Number(snapshot._turnVersion),
      playedCount: Number(snapshot.playedCount)
    };
    const originalUid = String(snapshot.turnUid);
    const otherUid = room.players.find(player => String(player.uid) !== originalUid)?.uid;
    assert.ok(otherUid);
    assert.ok(staleTicket.turnVersion >= 0);

    room.turnUid = String(otherUid);
    game.serialize(room);
    room.turnUid = originalUid;
    const currentSnapshot = game.serialize(room);
    assert.ok(Number(currentSnapshot._turnVersion) > staleTicket.turnVersion);

    const staleAction = game.timeoutTurn(threadId, originalUid, staleTicket);
    assert.equal(staleAction.code, "NO_TURN");
    staleTimer.callback();
    assert.equal(callbackCount, 0);
  } finally {
    game.removeRoom(threadId);
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("Sâm Rust lobby timer rejects a replacement room with the same room code", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "sam-rust-stale-lobby-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) {
    code = String(10000 + ((Number(code) + 1) % 89999));
  }
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
    id: code,
    gameToken: "sam-rust-old-lobby-" + threadId,
    now: 1_000
  });
  assert.equal(created.ok, true);

  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  const scheduled = [];
  global.setTimeout = (callback, delay) => {
    const timer = { callback, delay, cleared: false, unref() {} };
    scheduled.push(timer);
    return timer;
  };
  global.clearTimeout = timer => { if (timer) timer.cleared = true; };
  let callbackCount = 0;
  try {
    assert.equal(game.watchLobby(threadId, () => { callbackCount++; }, 60_000), true);
    const staleTimer = scheduled.at(-1);
    assert.equal(game.removeRoom(threadId), true);

    const replacement = game.create(threadId, { uid: "p1", name: "Player 1" }, {
      id: code,
      gameToken: "sam-rust-fresh-lobby-" + threadId,
      now: 2_000
    });
    assert.equal(replacement.ok, true);
    staleTimer.callback();
    assert.equal(callbackCount, 0);
    assert.equal(game.get(threadId).gameToken, "sam-rust-fresh-lobby-" + threadId);
  } finally {
    game.removeRoom(threadId);
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("Sâm turn and lobby timer deadlines are issued and validated by Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "sam-rust-timeout-deadline-" + Date.now();
  const originalNow = Date.now;
  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  const scheduled = [];
  let now = 10_000;
  let turnExpired = 0;
  let lobbyExpired = 0;
  Date.now = () => now;
  global.setTimeout = (callback, delay) => {
    const timer = { callback, delay, cleared: false, unref() {} };
    scheduled.push(timer);
    return timer;
  };
  global.clearTimeout = timer => { if (timer) timer.cleared = true; };

  try {
    const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
      id: "54329",
      gameToken: "sam-rust-timeout-token-" + threadId,
      now
    });
    assert.equal(created.ok, true);
    assert.equal(game.join(threadId, "54329", { uid: "p2", name: "Player 2" }).ok, true);

    let randomState = 0x41ac9e37;
    const random = () => {
      randomState = (Math.imul(randomState, 1_664_525) + 1_013_904_223) >>> 0;
      return randomState / 0x1_0000_0000;
    };
    assert.equal(game.start(threadId, "p1", random).ok, true);
    assert.equal(game.watchTurn(threadId, () => { turnExpired++; }, 60_000), true);
    const firstTurnTimer = scheduled.at(-1);
    assert.equal(firstTurnTimer.delay, 60_000);
    const firstTurnDeadline = game.get(threadId).turnDeadlineAt;
    assert.equal(firstTurnDeadline, now + 60_000);

    firstTurnTimer.callback();
    assert.equal(turnExpired, 0, "early timeout callback must be rejected");

    assert.equal(game.watchTurn(threadId, () => { turnExpired++; }, 60_000), true);
    const validTurnTimer = scheduled.at(-1);
    const validTurnDeadline = game.get(threadId).turnDeadlineAt;
    now = validTurnDeadline;
    validTurnTimer.callback();
    assert.equal(turnExpired, 1);

    game.removeRoom(threadId);
    const lobbyThread = threadId + "-lobby";
    const lobbyCreated = game.create(lobbyThread, { uid: "p1", name: "Player 1" }, {
      id: "54330",
      gameToken: "sam-rust-timeout-lobby-" + lobbyThread,
      now
    });
    assert.equal(lobbyCreated.ok, true);
    assert.equal(game.watchLobby(lobbyThread, () => { lobbyExpired++; }, 60_000), true);
    const lobbyTimer = scheduled.at(-1);
    assert.equal(lobbyTimer.delay, 60_000);
    const lobbyDeadline = game.get(lobbyThread).lobbyDeadlineAt;
    assert.equal(lobbyDeadline, now + 60_000);

    lobbyTimer.callback();
    assert.equal(lobbyExpired, 0);
    now = lobbyDeadline;
    assert.equal(game.watchLobby(lobbyThread, () => { lobbyExpired++; }, 60_000), true);
    const validLobbyTimer = scheduled.at(-1);
    now = game.get(lobbyThread).lobbyDeadlineAt;
    validLobbyTimer.callback();
    assert.equal(lobbyExpired, 1);
  } finally {
    game.removeRoom(threadId);
    game.removeRoom(threadId + "-lobby");
    Date.now = originalNow;
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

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

test("Sâm Rust service deals cards and resolves white hands through one Rust operation", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "sam-rust-deal-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) code = String(10000 + ((Number(code) + 1) % 89999));
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
    id: code,
    gameToken: "sam-rust-deal-token-" + threadId,
    now: 1_000
  });
  assert.equal(created.ok, true);
  assert.equal(game.join(threadId, code, { uid: "p2", name: "Player 2" }).ok, true);

  let randomState = 0x51a7c0de;
  let randomCalls = 0;
  const deterministicRandom = () => {
    randomCalls += 1;
    randomState = (Math.imul(randomState, 1_664_525) + 1_013_904_223) >>> 0;
    return randomState / 0x1_0000_0000;
  };
  const started = game.start(threadId, "p1", deterministicRandom);
  assert.equal(started.ok, true);
  assert.equal(randomCalls, 52);

  const room = game.get(threadId);
  assert.ok(["playing", "finished"].includes(room.status));
  assert.equal(room.players.length, 2);
  assert.equal(room.hands.p1.length, 10);
  assert.equal(room.hands.p2.length, 10);
  assert.equal(new Set([...room.hands.p1, ...room.hands.p2].map(card => card.id)).size, 20);
  if (room.status === "finished") assert.ok(room.whiteHand?.uid);

  game.removeRoom(threadId);
});

test("Sâm Rust service generates unique room codes and UUID game tokens", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const suffix = Date.now();
  const firstThread = "sam-rust-generated-identifiers-a-" + suffix;
  const secondThread = "sam-rust-generated-identifiers-b-" + suffix;
  const first = game.create(firstThread, { uid: "p1", name: "Player 1" });
  const second = game.create(secondThread, { uid: "p2", name: "Player 2" });
  assert.equal(first.ok, true);
  assert.equal(second.ok, true);

  for (const room of [first.state, second.state]) {
    assert.match(room.id, /^\d{5}$/);
    assert.match(room.gameToken, /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/);
  }
  assert.notEqual(first.state.id, second.state.id);
  assert.notEqual(first.state.gameToken, second.state.gameToken);

  game.removeRoom(firstThread);
  game.removeRoom(secondThread);
});

test("Sâm Rust service parses move text and preserves parser errors", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "sam-rust-play-parser-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" });
  assert.equal(created.ok, true);
  assert.equal(game.join(threadId, created.room.id, { uid: "p2", name: "Player 2" }).ok, true);

  const room = game.get(threadId);
  Object.assign(room, {
    status: "playing",
    hands: {
      p1: [
        { rank: 3, suit: "b", id: "3b" },
        { rank: 3, suit: "ch", id: "3ch" },
        { rank: 4, suit: "b", id: "4b" }
      ],
      p2: [{ rank: 5, suit: "b", id: "5b" }]
    },
    turnUid: "p1",
    firstPlayerUid: "p1",
    lastPlayerUid: null,
    lastPlay: null,
    currentCombo: null,
    passed: new Set(),
    playedCount: 0,
    finishOrder: [],
    playedByUid: {}
  });
  game.serialize(room);

  const invalid = game.play(threadId, "p1", "doi 8");
  assert.equal(invalid.ok, false);
  assert.equal(invalid.code, "NOT_ENOUGH_CARDS");
  assert.equal(room.hands.p1.length, 3);

  const played = game.play(threadId, "p1", "doi3");
  assert.equal(played.ok, true);
  assert.equal(played.combo.type, "pair");
  assert.equal(room.hands.p1.length, 1);
  assert.equal(room.turnUid, "p2");
  game.removeRoom(threadId);
});


test("Sâm adapter skips unchanged room writebacks but syncs legacy object mutations", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm service addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const original = nativeCore.trySamServiceOperation;
  let replacements = 0;
  nativeCore.trySamServiceOperation = function (operation, payload) {
    if (operation === "replace") replacements++;
    return original.call(this, operation, payload);
  };

  const threadId = "sam-rust-writeback-cache-" + Date.now();
  try {
    const created = game.create(threadId, { uid: "p1", name: "Player 1" });
    assert.equal(created.ok, true);
    const room = created.state;

    game.snapshot(room);
    game.snapshot(room);
    assert.equal(replacements, 0, "unchanged rooms must not be serialized back to Rust");

    room.players[0].name = "Updated Player";
    game.snapshot(room);
    assert.equal(replacements, 1, "a legacy direct mutation must be synchronized once");
    game.snapshot(room);
    assert.equal(replacements, 1, "the synchronized snapshot must become clean");
  } finally {
    nativeCore.trySamServiceOperation = original;
    game.removeRoom(threadId);
  }
});
