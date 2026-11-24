"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const game = require("../core/runtime/services/games/tlmnService");

test("Tiến Lên service delegates room lifecycle and metadata persistence to Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "tlmn-rust-adapter-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) code = String(10000 + ((Number(code) + 1) % 89999));
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
    code,
    gameToken: "tlmn-rust-token-" + threadId,
    bet: 5_000,
    mode: "nhatnhi",
    now: 1_000
  });
  assert.equal(created.ok, true);
  const room = game.get(threadId);
  assert.equal(room, created.state);
  assert.equal(game.getByCode(code), room);

  const joined = game.join(threadId, code, { uid: "p2", name: "Player 2", ai: true });
  assert.equal(joined.ok, true);
  assert.equal(game.get(threadId), room);
  assert.equal(room.players.length, 2);
  assert.equal(room.players[1].ai, true);

  assert.equal(game.updateBet(threadId, "p1", 8_000).room.bet, 8_000);
  assert.equal(game.updateMode(threadId, "p1", "demla").room.mode, "demla");
  assert.equal(game.updateBet(threadId, "p2", 9_000).code, "NOT_OWNER");

  room.reservePerPlayer = 800_000;
  room.locked = { p1: 800_000 };
  room.lockPending = { p2: { amount: 800_000, transactionId: "tlmn-pending" } };
  room.messageCards.group.push({ msgId: "group-msg", cliMsgId: "group-cli" });
  room.practice = true;
  room.practiceWinnerUid = "p1";
  const saved = game.serialize(room);
  assert.equal(saved.reservePerPlayer, 800_000);
  assert.equal(saved.lockPending.p2.transactionId, "tlmn-pending");
  assert.equal(saved.messageCards.group[0].msgId, "group-msg");
  assert.equal(saved.practiceWinnerUid, "p1");

  assert.ok(game.removeRoom(threadId));
  const restored = game.restore(saved);
  assert.ok(restored);
  assert.equal(game.get(threadId), restored);
  assert.equal(game.getByCode(code), restored);
  assert.equal(restored.reservePerPlayer, 800_000);
  assert.equal(restored.lockPending.p2.transactionId, "tlmn-pending");
  assert.equal(restored.messageCards.group[0].msgId, "group-msg");
  assert.equal(restored.practiceWinnerUid, "p1");
  game.removeRoom(threadId);
});

test("Tiến Lên Rust service reset preserves reservation metadata", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-reset-" + Date.now();
  const created = game.create(threadId, { uid: "owner" });
  assert.equal(created.ok, true);
  const room = game.get(threadId);
  room.status = "playing";
  room.hands = { owner: [] };
  room.activeUids = ["owner"];
  room.turnUid = "owner";
  room.reservePerPlayer = 123_456;
  room.locked = { owner: 123_456 };
  game.serialize(room);

  assert.equal(game.resetToWaiting(threadId), true);
  assert.equal(room.status, "waiting");
  assert.equal(room.reservePerPlayer, 123_456);
  assert.equal(room.locked.owner, 123_456);
  assert.equal(room.hands, null);
  game.removeRoom(threadId);
});

test("Tiến Lên service delegates pass and clears a completed trick in Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-pass-" + Date.now();
  const created = game.create(threadId, { uid: "p1" });
  assert.equal(created.ok, true);
  const code = created.state.id;
  game.join(threadId, code, { uid: "p2" });
  const room = game.get(threadId);
  room.status = "playing";
  room.activeUids = ["p1", "p2"];
  room.turnUid = "p2";
  room.lastPlayerUid = "p1";
  room.currentCombo = {
    type: "single", length: 1, mainRank: 3,
    cards: [{ rank: 3, suit: "b", id: "3b" }]
  };
  room.lastPlay = { uid: "p1", cards: [{ rank: 3, suit: "b", id: "3b" }] };
  game.serialize(room);

  const result = game.pass(threadId, "p2");
  assert.equal(result.ok, true);
  assert.equal(result.roundCleared, true);
  assert.equal(result.state, room);
  assert.equal(room.turnUid, "p1");
  assert.equal(room.currentCombo, null);
  assert.equal(room.passed.size, 0);
  game.removeRoom(threadId);
});

test("Tiến Lên service delegates valid plays and trick updates to Rust", t => {test("Tiến Lên Rust service parses move text and preserves parser errors", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-play-parser-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2", name: "Player 2" });
  const room = game.get(threadId);
  Object.assign(room, {
    status: "playing",
    activeUids: ["p1", "p2"],
    hands: {
      p1: [
        { rank: 3, suit: "b", id: "3b" },
        { rank: 3, suit: "c", id: "3c" },
        { rank: 4, suit: "b", id: "4b" }
      ],
      p2: [{ rank: 5, suit: "b", id: "5b" }]
    },
    turnUid: "p1",
    lastPlayerUid: null,
    currentCombo: null,
    lastPlay: null,
    passed: new Set()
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


  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-play-" + Date.now();
  const created = game.create(threadId, { uid: "p1" });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2" });
  const room = game.get(threadId);
  room.status = "playing";
  room.activeUids = ["p1", "p2"];
  room.hands = {
    p1: [{ rank: 3, suit: "b", id: "3b" }, { rank: 5, suit: "b", id: "5b" }],
    p2: [{ rank: 4, suit: "b", id: "4b" }, { rank: 6, suit: "b", id: "6b" }]
  };
  room.turnUid = "p1";
  room.currentCombo = null;
  room.lastPlayerUid = null;
  room.lastPlay = null;
  room.passed.clear();
  game.serialize(room);

  const played = game.play(threadId, "p1", "3b");
  assert.equal(played.ok, true);
  assert.equal(played.combo.type, "single");
  assert.equal(played.handCount, 1);
  assert.equal(room.turnUid, "p2");
  assert.equal(room.hands.p1.length, 1);
  assert.equal(room.lastPlay.uid, "p1");
  game.removeRoom(threadId);
});

test("Tiến Lên service delegates start and previous-winner lead to Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-start-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2", name: "Player 2" });
  const room = game.get(threadId);
  room.previousWinnerUid = "p2";
  game.serialize(room);

  const started = game.start(threadId, "p1", () => 0.37);
  assert.equal(started.ok, true);
  assert.equal(started.finished, false);
  assert.equal(started.state, room);
  assert.equal(room.status, "playing");
  assert.equal(room.turnUid, "p2");
  assert.equal(room.activeUids.length, 2);
  assert.equal(room.hands.p1.length, 13);
  assert.equal(room.hands.p2.length, 13);
  assert.equal(room.deckLeft, 26);
  game.removeRoom(threadId);
});

test("Tiến Lên Rust start refuses non-owner and countdown-locked start", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-start-guards-" + Date.now();
  const created = game.create(threadId, { uid: "p1" });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2" });
  const room = game.get(threadId);
  assert.equal(game.start(threadId, "p2", () => 0.5).code, "NOT_OWNER");
  room.startCountdownAt = Date.now() + 1000;
  game.serialize(room);
  assert.equal(game.start(threadId, "p1", () => 0.5).code, "STARTING");
  room.startCountdownAt = null;
  game.serialize(room);
  game.removeRoom(threadId);
});


test("Tiến Lên finalization and settlement are delegated to Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-finish-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, { bet: 1_000 });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2", name: "Player 2" });
  const room = game.get(threadId);
  Object.assign(room, {
    status: "playing",
    activeUids: ["p2"],
    finishOrder: ["p1"],
    hands: {
      p1: [],
      p2: [{ rank: 3, suit: "b", id: "3b" }]
    },
    turnUid: "p2",
    settlement: null,
    settled: false
  });
  game.serialize(room);

  const results = game.finishRoom(room, 99_999);
  assert.equal(room.status, "finished");
  assert.equal(room.finishedAt, 99_999);
  assert.deepEqual(results.map(item => item.uid), ["p1", "p2"]);
  assert.equal(room.settlement.winnerUid, "p1");
  assert.equal(room.settlement.transfers[0].amount, 1_000);
  assert.equal(room.settlement.net.p1, 1_000);
  assert.equal(room.settlement.net.p2, -1_000);
  game.removeRoom(threadId);
});

test("Tiến Lên timeout auto-passes a response and auto-plays the lowest lead card in Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const passThread = "tlmn-rust-timeout-pass-" + Date.now();
  const passRoom = game.create(passThread, { uid: "p1" });
  assert.equal(passRoom.ok, true);
  game.join(passThread, passRoom.state.id, { uid: "p2" });
  const responseRoom = game.get(passThread);
  responseRoom.status = "playing";
  responseRoom.activeUids = ["p1", "p2"];
  responseRoom.hands = {
    p1: [{ rank: 3, suit: "b", id: "3b" }],
    p2: [{ rank: 4, suit: "b", id: "4b" }, { rank: 6, suit: "b", id: "6b" }]
  };
  responseRoom.turnUid = "p2";
  responseRoom.lastPlayerUid = "p1";
  responseRoom.currentCombo = {
    type: "single", length: 1, mainRank: 3,
    cards: [{ rank: 3, suit: "b", id: "3b" }]
  };
  responseRoom.lastPlay = { uid: "p1", cards: [{ rank: 3, suit: "b", id: "3b" }] };
  game.serialize(responseRoom);
  const passed = game.timeoutTurn(passThread, "p2");
  assert.equal(passed.ok, true);
  assert.equal(passed.action, "pass");
  assert.equal(passed.timedOut, true);
  assert.equal(responseRoom.turnUid, "p1");
  assert.equal(responseRoom.currentCombo, null);
  game.removeRoom(passThread);

  const leadThread = "tlmn-rust-timeout-play-" + Date.now();
  const leadCreated = game.create(leadThread, { uid: "p1" });
  assert.equal(leadCreated.ok, true);
  game.join(leadThread, leadCreated.state.id, { uid: "p2" });
  const leadRoom = game.get(leadThread);
  leadRoom.status = "playing";
  leadRoom.activeUids = ["p1", "p2"];
  leadRoom.hands = {
    p1: [{ rank: 5, suit: "b", id: "5b" }, { rank: 3, suit: "b", id: "3b" }],
    p2: [{ rank: 4, suit: "b", id: "4b" }]
  };
  leadRoom.turnUid = "p1";
  leadRoom.lastPlayerUid = null;
  leadRoom.currentCombo = null;
  leadRoom.lastPlay = null;
  leadRoom.passed.clear();
  game.serialize(leadRoom);
  const played = game.timeoutTurn(leadThread, "p1");
  assert.equal(played.ok, true);
  assert.equal(played.action, "play");
  assert.equal(played.timedOut, true);
  assert.equal(played.combo.cards[0].id, "3b");
  assert.equal(leadRoom.hands.p1.length, 1);
  assert.equal(leadRoom.turnUid, "p2");
  game.removeRoom(leadThread);
});

test("Tiến Lên Rust turn timer rejects a stale callback after the same player gets the turn again", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "tlmn-rust-stale-turn-ticket-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2", name: "Player 2" });
  const room = game.get(threadId);
  room.status = "playing";
  room.activeUids = ["p1", "p2"];
  room.turnUid = "p1";
  room.playedCount = 4;
  room.hands = { p1: [], p2: [] };
  game.serialize(room);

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
    const staleTicket = {
      uid: "p1",
      turnVersion: Number(room._turnVersion),
      roomId: String(room.id),
      gameToken: String(room.gameToken),
      playedCount: Number(room.playedCount)
    };
    assert.ok(staleTicket.turnVersion >= 0);

    room.turnUid = "p2";
    game.serialize(room);
    room.turnUid = "p1";
    game.serialize(room);
    const currentSnapshot = game.serialize(room);
    assert.ok(Number(currentSnapshot._turnVersion) > staleTicket.turnVersion);

    const staleAction = game.timeoutTurn(threadId, "p1", staleTicket);
    assert.equal(staleAction.code, "NO_TURN");
    staleTimer.callback();
    assert.equal(callbackCount, 0);
  } finally {
    game.removeRoom(threadId);
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("Tiến Lên Rust lobby timer rejects a restored replacement with a fresh game token", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "tlmn-rust-stale-lobby-ticket-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" });
  assert.equal(created.ok, true);
  const room = game.get(threadId);
  const saved = game.serialize(room);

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
    const restored = game.restore({
      ...saved,
      gameToken: "fresh-" + threadId,
      createdAt: Number(saved.createdAt || 0) + 1
    });
    assert.ok(restored);
    assert.equal(restored.gameToken, "fresh-" + threadId);

    staleTimer.callback();
    assert.equal(callbackCount, 0);
  } finally {
    game.removeRoom(threadId);
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("Tiến Lên timeout refuses to act while escrow cancellation is pending", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-timeout-cancel-" + Date.now();
  const created = game.create(threadId, { uid: "p1" });
  assert.equal(created.ok, true);
  const room = game.get(threadId);
  room.status = "finished";
  room.cancelPending = true;
  game.serialize(room);
  assert.equal(game.timeoutTurn(threadId, "p1").code, "CANCEL_PENDING");
  game.removeRoom(threadId);
});

test("Tiến Lên service delegates waiting and playing leave transitions to Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const waitingThread = "tlmn-rust-leave-waiting-" + Date.now();
  const created = game.create(waitingThread, { uid: "p1", name: "Player 1" });
  assert.equal(created.ok, true);
  game.join(waitingThread, created.state.id, { uid: "p2", name: "Player 2" });
  const waitingRoom = game.get(waitingThread);
  const ownerLeft = game.leave(waitingThread, "p1");
  assert.equal(ownerLeft.ok, true);
  assert.equal(waitingRoom.ownerId, "p2");
  assert.equal(waitingRoom.ownerName, "Player 2");
  const empty = game.leave(waitingThread, "p2");
  assert.equal(empty.ok, true);
  assert.equal(empty.empty, true);
  assert.equal(game.get(waitingThread), null);

  const playingThread = "tlmn-rust-leave-playing-" + Date.now();
  const createdPlaying = game.create(playingThread, { uid: "p1", name: "Leader" });
  assert.equal(createdPlaying.ok, true);
  game.join(playingThread, createdPlaying.state.id, { uid: "p2", name: "Player 2" });
  game.join(playingThread, createdPlaying.state.id, { uid: "p3", name: "Player 3" });
  const room = game.get(playingThread);
  room.status = "playing";
  room.activeUids = ["p1", "p2", "p3"];
  room.turnUid = "p2";
  room.lastPlayerUid = "p1";
  room.currentCombo = {
    type: "single", length: 1, mainRank: 3,
    cards: [{ rank: 3, suit: "b", id: "3b" }]
  };
  room.lastPlay = { uid: "p1", cards: [{ rank: 3, suit: "b", id: "3b" }] };
  room.passed = new Set(["p2"]);
  room.hands = { p1: [], p2: [], p3: [] };
  game.serialize(room);

  const left = game.leave(playingThread, "p3");
  assert.equal(left.ok, true);
  assert.equal(left.forfeited, true);
  assert.equal(room.currentCombo, null);
  assert.equal(room.lastPlay, null);
  assert.equal(room.turnUid, "p1");
  assert.equal(room.passed.size, 0);
  assert.equal(room.forfeitUids.includes("p3"), true);
  game.removeRoom(playingThread);
});


test("Tiến Lên restore validation and state normalization are handled by Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }
  const threadId = "tlmn-rust-restore-" + Date.now();
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, { bet: 2_000 });
  assert.equal(created.ok, true);
  game.join(threadId, created.state.id, { uid: "p2", name: "Player 2" });
  const room = game.get(threadId);
  Object.assign(room, {
    status: "playing",
    activeUids: ["p1", "p2"],
    finishOrder: [],
    forfeitUids: [],
    hands: {
      p1: [{ rank: 3, suit: "b", id: "3b" }],
      p2: [{ rank: 4, suit: "b", id: "4b" }]
    },
    turnUid: "p1",
    lastPlayerUid: null,
    currentCombo: null,
    lastPlay: null,
    passed: new Set(["p2"])
  });
  const saved = game.serialize(room);
  assert.ok(saved);
  game.removeRoom(threadId);

  const invalidCard = JSON.parse(JSON.stringify(saved));
  invalidCard.hands.p1[0].id = "7b";
  assert.equal(game.restore(invalidCard), null);

  const duplicatePlayer = JSON.parse(JSON.stringify(saved));
  duplicatePlayer.players.push({ ...duplicatePlayer.players[0] });
  assert.equal(game.restore(duplicatePlayer), null);

  const restored = game.restore(saved);
  assert.ok(restored);
  assert.equal(restored.status, "playing");
  assert.equal(restored.turnUid, "p1");
  assert.ok(restored.passed instanceof Set);
  assert.deepEqual([...restored.passed], ["p2"]);
  assert.equal(restored.hands.p1[0].id, "3b");
  game.removeRoom(threadId);
});

test("Tiến Lên Rust service atomically deals a full deck and chooses a valid first player", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "tlmn-rust-atomic-deal-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) code = String(10000 + ((Number(code) + 1) % 89999));
  const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
    code,
    gameToken: "tlmn-atomic-deal-token-" + threadId,
    now: 1_000
  });
  assert.equal(created.ok, true);
  assert.equal(game.join(threadId, code, { uid: "p2", name: "Player 2" }).ok, true);

  let randomState = 0x71a2b3c4;
  let randomCalls = 0;
  const random = () => {
    randomCalls += 1;
    randomState = (Math.imul(randomState, 1_664_525) + 1_013_904_223) >>> 0;
    return randomState / 0x1_0000_0000;
  };
  const started = game.start(threadId, "p1", random);
  assert.equal(started.ok, true);
  assert.equal(randomCalls, 52);
  const room = game.get(threadId);
  assert.ok(["playing", "finished"].includes(room.status));
  assert.equal(room.hands.p1.length, 13);
  assert.equal(room.hands.p2.length, 13);
  assert.equal(room.deckLeft, 26);
  assert.ok(["p1", "p2"].includes(room.turnUid));
  assert.equal(new Set([...room.hands.p1, ...room.hands.p2].map(card => card.id)).size, 26);
  game.removeRoom(threadId);
});

test("Tiến Lên Rust practice deal preserves the fixed winner hand and deals remaining cards", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const threadId = "tlmn-rust-practice-deal-" + Date.now();
  let code = String(10000 + (Date.now() % 89999));
  while (game.getByCode(code)) code = String(10000 + ((Number(code) + 1) % 89999));
  const created = game.create(threadId, { uid: "owner", name: "Owner" }, {
    code,
    practice: true,
    gameToken: "tlmn-practice-deal-token-" + threadId,
    now: 1_000
  });
  assert.equal(created.ok, true);
  assert.equal(game.get(threadId).practiceWinnerUid, "owner");
  assert.equal(game.join(threadId, code, { uid: "opponent", name: "Opponent" }).ok, true);

  let randomCalls = 0;
  let state = 0x2a6f31c9;
  const random = () => {
    randomCalls += 1;
    state = (Math.imul(state, 1_664_525) + 1_013_904_223) >>> 0;
    return state / 0x1_0000_0000;
  };
  const started = game.start(threadId, "owner", random);
  assert.equal(started.ok, true);
  assert.equal(randomCalls, 103);
  const room = game.get(threadId);
  const practiceHand = room.hands.owner;
  assert.equal(room.status, "playing");
  assert.equal(practiceHand.length, 13);
  assert.ok(practiceHand.some(card => card.id === "3b"));
  for (const [rank, count] of [[15, 3], [14, 3], [13, 2], [12, 2], [11, 2]]) {
    assert.equal(practiceHand.filter(card => Number(card.rank) === rank).length, count);
  }
  assert.equal(room.hands.opponent.length, 13);
  assert.equal(room.deckLeft, 26);
  assert.equal(room.turnUid, "owner");
  assert.equal(new Set([...room.hands.owner, ...room.hands.opponent].map(card => card.id)).size, 26);
  game.removeRoom(threadId);
});

test("Tiến Lên Rust service generates room codes and UUID game tokens", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const suffix = Date.now();
  const firstThread = "tlmn-rust-generated-identifiers-a-" + suffix;
  const secondThread = "tlmn-rust-generated-identifiers-b-" + suffix;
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

test("Tiến Lên turn and lobby deadlines are issued and validated by Rust", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const originalNow = Date.now;
  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  const scheduled = [];
  let now = 10_000;
  let turnCallbacks = 0;
  let lobbyCallbacks = 0;
  Date.now = () => now;
  global.setTimeout = (callback, delay) => {
    const timer = { callback, delay, cleared: false, unref() {} };
    scheduled.push(timer);
    return timer;
  };
  global.clearTimeout = timer => { if (timer) timer.cleared = true; };

  const threadId = "tlmn-rust-deadline-" + originalNow();
  const lobbyThread = threadId + "-lobby";
  try {
    const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
      id: "54331", gameToken: "tlmn-deadline-" + threadId, now
    });
    assert.equal(created.ok, true);
    assert.equal(game.join(threadId, created.state.id, { uid: "p2", name: "Player 2" }).ok, true);
    let randomState = 0x423a91d7;
    const random = () => {
      randomState = (Math.imul(randomState, 1_664_525) + 1_013_904_223) >>> 0;
      return randomState / 0x1_0000_0000;
    };
    assert.equal(game.start(threadId, "p1", random).ok, true);
    assert.equal(game.watchTurn(threadId, () => { turnCallbacks++; }, 60_000), true);
    const earlyTurnTimer = scheduled.at(-1);
    assert.equal(earlyTurnTimer.delay, 60_000);
    const firstDeadline = game.get(threadId).turnDeadlineAt;
    assert.equal(firstDeadline, now + 60_000);
    earlyTurnTimer.callback();
    assert.equal(turnCallbacks, 0);

    assert.equal(game.watchTurn(threadId, () => { turnCallbacks++; }, 60_000), true);
    const validTurnTimer = scheduled.at(-1);
    now = game.get(threadId).turnDeadlineAt;
    validTurnTimer.callback();
    assert.equal(turnCallbacks, 1);

    game.removeRoom(threadId);
    const lobby = game.create(lobbyThread, { uid: "p1", name: "Player 1" }, {
      id: "54332", gameToken: "tlmn-deadline-lobby-" + lobbyThread, now
    });
    assert.equal(lobby.ok, true);
    assert.equal(game.watchLobby(lobbyThread, () => { lobbyCallbacks++; }, 60_000), true);
    const earlyLobbyTimer = scheduled.at(-1);
    assert.equal(earlyLobbyTimer.delay, 60_000);
    assert.equal(game.get(lobbyThread).lobbyDeadlineAt, now + 60_000);
    earlyLobbyTimer.callback();
    assert.equal(lobbyCallbacks, 0);

    assert.equal(game.watchLobby(lobbyThread, () => { lobbyCallbacks++; }, 60_000), true);
    const validLobbyTimer = scheduled.at(-1);
    now = game.get(lobbyThread).lobbyDeadlineAt;
    validLobbyTimer.callback();
    assert.equal(lobbyCallbacks, 1);
  } finally {
    game.removeRoom(threadId);
    game.removeRoom(lobbyThread);
    Date.now = originalNow;
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});



test("Tiến Lên adapter skips unchanged room writebacks but syncs legacy object mutations", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const original = nativeCore.tryTlmnServiceOperation;
  let replacements = 0;
  nativeCore.tryTlmnServiceOperation = function (operation, payload) {
    if (operation === "replace") replacements++;
    return original.call(this, operation, payload);
  };

  const threadId = "tlmn-rust-writeback-cache-" + Date.now();
  const code = String(Date.now()).slice(-5);
  try {
    const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
      code,
      gameToken: "tlmn-writeback-" + threadId,
      bet: 5_000,
      mode: "nhatnhi",
      now: 1_000
    });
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
    nativeCore.tryTlmnServiceOperation = original;
    game.removeRoom(threadId);
  }
});


test("Tiến Lên busy guard reuses synchronized room status without a second native call", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Tiến Lên service addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const original = nativeCore.tryTlmnServiceOperation;
  const operations = [];
  nativeCore.tryTlmnServiceOperation = function (operation, payload) {
    if (operation === "get" || operation === "replace" || operation === "is_busy") {
      operations.push(operation);
    }
    return original.call(this, operation, payload);
  };

  const threadId = "tlmn-busy-cache-" + Date.now();
  try {
    const created = game.create(threadId, { uid: "p1", name: "Player 1" }, {
      bet: 1_000,
      now: 1_000
    });
    assert.equal(created.ok, true);

    operations.length = 0;
    assert.equal(game.isBusy(threadId), true);
    assert.deepEqual(operations, [], "a clean cached room needs no native is_busy/get/replace");

    const room = game.get(threadId);
    room.status = "finished"; // Legacy integrations can still mutate the shared room object.
    operations.length = 0;
    assert.equal(game.isBusy(threadId), false);
    assert.deepEqual(operations, ["replace"], "legacy mutation is synchronized once; is_busy is not called");
  } finally {
    nativeCore.tryTlmnServiceOperation = original;
    game.removeRoom(threadId);
  }
});
