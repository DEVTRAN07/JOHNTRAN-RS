"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");

const engine = require("../core/games/caroEngine");
const game = require("../core/runtime/services/games/caroService");
const caroCommand = require("../plugins/commands/caro");
const nativeCore = require("../native");
const workerRender = require("../core/canvas/workerRender");

test("Caro engine creates a 16x16 board with 256 empty cells", () => {
  const board = engine.createBoard();
  assert.equal(board.length, 256);
  assert.ok(board.every(cell => cell === null));
});

test("five consecutive horizontal stones win", () => {
  const board = engine.createBoard();
  for (const cell of [1, 17, 2, 18, 3, 19, 4, 20]) {
    assert.equal(engine.placeMove(board, cell, cell < 17 ? "X" : "O").ok, true);
  }
  const result = engine.placeMove(board, 5, "X");
  assert.equal(result.won, true);
});

test("five stones cannot wrap from one row to the next", () => {
  const board = engine.createBoard();
  for (const cell of [15, 16, 17, 18]) {
    assert.equal(engine.placeMove(board, cell, "X").ok, true);
  }
  const result = engine.placeMove(board, 19, "X");
  assert.equal(result.won, false);
});

test("AI takes an immediate win and blocks an open four", () => {
  const winBoard = engine.createBoard();
  for (const cell of [34, 35, 36, 37]) engine.placeMove(winBoard, cell, "O");
  const winningCell = engine.chooseAiMove(winBoard, "O");
  assert.ok(winningCell >= 1 && winningCell <= 256);
  assert.equal(engine.placeMove(winBoard, winningCell, "O").won, true);

  const blockBoard = engine.createBoard();
  for (const cell of [50, 51, 52, 53]) engine.placeMove(blockBoard, cell, "X");
  const blockingCell = engine.chooseAiMove(blockBoard, "O");
  assert.ok([49, 54].includes(blockingCell));
});

test("PvP room assigns X to the first turn even when the host chooses O", () => {
  const threadId = "caro-pvp-test";
  const created = game.startPvp(threadId, { uid: "host", name: "Host", symbol: "O" });
  assert.equal(created.ok, true);
  assert.equal(created.session.status, "waiting");

  const joined = game.join(threadId, "guest", "Guest");
  assert.equal(joined.ok, true);
  assert.equal(joined.session.turnSymbol, "X");
  assert.equal(joined.session.turnUid, "guest");

  assert.equal(game.move(threadId, "host", 1).code, "NOT_TURN");
  assert.equal(game.move(threadId, "guest", 1).ok, true);
  assert.equal(game.get(threadId).turnSymbol, "O");
  assert.equal(game.move(threadId, "host", 2).ok, true);
  game.finish(threadId);
});

test("solo mode supports the human choosing O and moving first", () => {
  const threadId = "caro-solo-test";
  const created = game.startSolo(threadId, {
    uid: "human",
    name: "Human",
    symbol: "O",
    humanFirst: true
  });
  assert.equal(created.ok, true);
  assert.equal(created.session.turnSymbol, "O");
  assert.equal(created.session.turnUid, "human");
  const move = game.move(threadId, "human", 136);
  assert.equal(move.ok, true);
  assert.equal(game.get(threadId).turnSymbol, "X");
  assert.equal(game.botMove(threadId).ok, true);
  assert.equal(game.get(threadId).turnUid, "human");
  game.finish(threadId);
});

test("Caro awards stars and keeps per-mode/month leaderboard counters", async () => {
  const users = new Map();
  const mockUsers = {
    async getData(uid) {
      return { data: users.get(String(uid)) || {} };
    },
    async setData(uid, data) {
      users.set(String(uid), data);
    },
    getAll() {
      return [...users.entries()].map(([userId, data]) => ({ userId, data }));
    }
  };

  const player = { uid: "score-user", name: "Score User", kind: "human" };
  const win = await caroCommand._test.updateCaroStats(mockUsers, player, "solo", "win");
  assert.equal(win.stars, 2);
  assert.equal(win.actualStarsDelta, 2);

  const loss = await caroCommand._test.updateCaroStats(mockUsers, player, "pvp", "loss");
  assert.equal(loss.stars, 1);
  assert.equal(loss.actualStarsDelta, -1);

  const data = users.get("score-user").caro;
  assert.equal(data.solo.wins, 1);
  assert.equal(data.pvp.losses, 1);
  const month = caroCommand._test.currentMonthKey();
  assert.equal(data.months[month].solo.points, 2);
  assert.equal(data.months[month].pvp.points, -1);

  const ranking = await caroCommand._test.leaderboard(mockUsers, "all");
  assert.equal(ranking[0].name, "Score User");
  assert.equal(ranking[0].rankingPoints, 1);
});


test("Caro board replacement recalls the previous canvas card for that group", async () => {
  const threadId = "caro-recall-group";
  const otherThreadId = "caro-recall-other-group";
  const calls = [];
  const api = {
    async undo(payload, targetThreadId, type) {
      calls.push({ payload, threadId: targetThreadId, type });
      return { status: 1 };
    }
  };

  caroCommand._test.rememberBoardResponse(threadId, {
    message: null,
    attachment: [
      { msgId: 101, cliMsgId: "caro-image-101" }
    ]
  });
  caroCommand._test.rememberBoardResponse(otherThreadId, {
    message: null,
    attachment: [
      { msgId: 202, cliMsgId: "caro-image-202" }
    ]
  });

  assert.equal(await caroCommand._test.recallPreviousBoard(api, threadId, 1), true);
  assert.deepEqual(calls, [{
    payload: { msgId: 101, cliMsgId: "caro-image-101" },
    threadId,
    type: 1
  }]);

  assert.equal(await caroCommand._test.recallPreviousBoard(api, threadId, 1), true);
  assert.equal(calls.length, 1, "a recalled card must not be recalled twice");
  assert.equal(await caroCommand._test.recallPreviousBoard(api, otherThreadId, 1), true);
  assert.equal(calls.length, 2, "recalling one group must not affect another group");
});

test("Caro sends a replacement board before recalling the previous image", async () => {
  const threadId = "caro-send-before-recall";
  const calls = [];
  caroCommand._test.rememberBoardResponse(threadId, {
    attachment: [{ msgId: 501, cliMsgId: "old-board" }]
  });

  const api = {
    async undo(payload) {
      calls.push("undo:" + payload.cliMsgId);
    }
  };
  const response = await caroCommand._test.sendBoardReplacement(api, threadId, 1, async () => {
    calls.push("send:new-board");
    return {
      message: { msgId: 502, cliMsgId: "new-caption" },
      attachment: [{ msgId: 503, cliMsgId: "new-board" }]
    };
  });

  assert.deepEqual(calls, ["send:new-board", "undo:old-board"]);
  assert.equal(response.attachment[0].cliMsgId, "new-board");

  await caroCommand._test.recallPreviousBoard(api, threadId, 1);
  assert.deepEqual(calls, [
    "send:new-board",
    "undo:old-board",
    "undo:new-caption",
    "undo:new-board"
  ], "the next update must recall the newly sent board, not the already recalled one");
});

test("Caro keeps the previous image when sending a replacement fails", async () => {
  const threadId = "caro-send-failure-keeps-old";
  const calls = [];
  caroCommand._test.rememberBoardResponse(threadId, {
    attachment: [{ msgId: 511, cliMsgId: "still-visible-board" }]
  });

  const api = {
    async undo(payload) {
      calls.push("undo:" + payload.cliMsgId);
    }
  };
  await assert.rejects(
    caroCommand._test.sendBoardReplacement(api, threadId, 1, async () => {
      calls.push("send:failed");
      throw new Error("Zalo send failed");
    }),
    /Zalo send failed/
  );

  assert.deepEqual(calls, ["send:failed"]);
  assert.equal(await caroCommand._test.recallPreviousBoard(api, threadId, 1), true);
  assert.deepEqual(calls, ["send:failed", "undo:still-visible-board"]);
});

test("Caro does not recall the previous image when Zalo returns no IDs for the new board", async () => {
  const threadId = "caro-send-no-ids-keeps-old";
  const calls = [];
  caroCommand._test.rememberBoardResponse(threadId, {
    attachment: [{ msgId: 521, cliMsgId: "tracked-old-board" }]
  });

  const response = await caroCommand._test.sendBoardReplacement({
    async undo(payload) { calls.push("undo:" + payload.cliMsgId); }
  }, threadId, 1, async () => {
    calls.push("send:new-without-ids");
    return { message: null, attachment: [] };
  });

  assert.deepEqual(response, { message: null, attachment: [] });
  assert.deepEqual(calls, ["send:new-without-ids"]);
  assert.equal(await caroCommand._test.recallPreviousBoard({
    async undo(payload) { calls.push("undo:" + payload.cliMsgId); }
  }, threadId, 1), true);
  assert.deepEqual(calls, ["send:new-without-ids", "undo:tracked-old-board"]);
});

test("Caro card recall handles captions and all attachment message IDs", async () => {
  const threadId = "caro-recall-multiple";
  const seen = [];
  const response = {
    message: { msgId: 1, cliMsgId: "caption-1" },
    attachment: [
      { msgId: 2, cliMsgId: "image-2" },
      { msgId: 3, cliMsgId: "image-3" },
      { msgId: 2, cliMsgId: "image-2" }
    ]
  };
  const targets = caroCommand._test.getBoardRecallTargets(response);
  assert.deepEqual(targets, [
    { msgId: 1, cliMsgId: "caption-1" },
    { msgId: 2, cliMsgId: "image-2" },
    { msgId: 3, cliMsgId: "image-3" }
  ]);

  const api = {
    async undo(payload, targetThreadId, type) {
      seen.push({ payload, threadId: targetThreadId, type });
    }
  };
  const result = await caroCommand._test.recallBoardMessages(api, threadId, 1, targets);
  assert.equal(result.recalled, 3);
  assert.equal(result.failed.length, 0);
  assert.equal(seen.length, 3);
});

test("Caro board recall keeps failed IDs so the next update can retry", async () => {
  const threadId = "caro-recall-retry";
  const target = { msgId: 404, cliMsgId: "caro-image-retry" };
  caroCommand._test.rememberBoardResponse(threadId, { attachment: [target] });

  let attempts = 0;
  const failingApi = {
    async undo() {
      attempts += 1;
      throw new Error("temporary Zalo error");
    }
  };
  assert.equal(await caroCommand._test.recallPreviousBoard(failingApi, threadId, 1), false);
  assert.equal(attempts, 1);

  const nextBoard = { msgId: 405, cliMsgId: "caro-image-next" };
  caroCommand._test.rememberBoardResponse(threadId, { attachment: [nextBoard] });
  const successfulApi = {
    async undo(payload) {
      assert.ok(
        [target, nextBoard].some(item => item.msgId === payload.msgId && item.cliMsgId === payload.cliMsgId),
        "retry should include both the failed old card and the current card"
      );
      attempts += 1;
    }
  };
  assert.equal(await caroCommand._test.recallPreviousBoard(successfulApi, threadId, 1), true);
  assert.equal(attempts, 3);
});


test("Caro lifecycle distinguishes occupied and active groups", () => {
  const threadId = "caro-lifecycle-" + Date.now();
  const waiting = game.startPvp(threadId, { uid: "host", name: "Host" });
  assert.equal(waiting.ok, true);
  assert.equal(game.isBusy(threadId), true, "waiting lobby reserves the group");
  assert.equal(game.isPlaying(threadId), false, "waiting lobby is not accepting board moves");

  game.stop(threadId);
  assert.equal(game.isBusy(threadId), false, "ended sessions must not block other games");
  assert.equal(game.isPlaying(threadId), false);

  const restarted = game.startSolo(threadId, { uid: "human", name: "Human" });
  assert.equal(restarted.ok, true, "a new game can replace an ended session");
  assert.equal(game.isBusy(threadId), true);
  assert.equal(game.isPlaying(threadId), true);
  game.finish(threadId);
  assert.equal(game.isBusy(threadId), false);
});


test("Caro busy and playing guards use compact Rust boolean operations", t => {
  const diagnostics = game.getNativeDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Caro service addon is not built or has been explicitly disabled");
    return;
  }

  const nativeCore = require("../native");
  const original = nativeCore.tryCaroServiceOperation;
  const operations = [];
  nativeCore.tryCaroServiceOperation = function (operation, payload) {
    if (operation === "is_busy" || operation === "is_playing" || operation === "get") {
      operations.push(operation);
    }
    return original.call(this, operation, payload);
  };

  const threadId = "caro-boolean-guards-" + Date.now();
  try {
    assert.equal(game.startPvp(threadId, { uid: "host", name: "Host" }).ok, true);
    operations.length = 0;

    assert.equal(game.isBusy(threadId), true);
    assert.equal(game.isPlaying(threadId), false);
    assert.deepEqual(operations, ["is_busy", "is_playing"]);
    assert.equal(operations.includes("get"), false);

    game.join(threadId, "guest", "Guest");
    operations.length = 0;
    assert.equal(game.isPlaying(threadId), true);
    assert.deepEqual(operations, ["is_playing"]);
  } finally {
    nativeCore.tryCaroServiceOperation = original;
    game.finish(threadId);
  }
});

test("Caro schedules human-turn and lobby deadlines from Rust tickets", () => {
  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  const originalNow = Date.now;
  const scheduled = [];
  let now = 10_000;
  Date.now = () => now;
  global.setTimeout = (callback, delay) => {
    const timer = { callback, delay, cleared: false, unref() {} };
    scheduled.push(timer);
    return timer;
  };
  global.clearTimeout = timer => { if (timer) timer.cleared = true; };

  const turnThread = "caro-rust-turn-deadline-" + originalNow();
  const lobbyThread = "caro-rust-lobby-deadline-" + originalNow();
  let expiredTurns = 0;
  let expiredLobbies = 0;

  try {
    assert.equal(game.startPvp(turnThread, { uid: "host", name: "Host", now }).ok, true);
    assert.equal(game.join(turnThread, "guest", "Guest").ok, true);
    assert.equal(game.watchTurn(turnThread, () => { expiredTurns += 1; }), true);
    const turnTimer = scheduled.at(-1);
    const turnSession = game.get(turnThread);
    assert.equal(turnSession.turnDeadlineAt, now + game.MOVE_TIMEOUT_MS);
    assert.equal(turnTimer.delay, game.MOVE_TIMEOUT_MS);

    // A callback fired before the Rust deadline is rejected.
    turnTimer.callback();
    assert.equal(expiredTurns, 0);

    // Schedule again and fire at the exact Rust-owned deadline.
    assert.equal(game.watchTurn(turnThread, () => { expiredTurns += 1; }), true);
    const validTurnTimer = scheduled.at(-1);
    now = turnSession.turnDeadlineAt;
    validTurnTimer.callback();
    assert.equal(expiredTurns, 1);

    now = 20_000;
    assert.equal(game.startPvp(lobbyThread, { uid: "lobby-owner", name: "Lobby", now }).ok, true);
    assert.equal(game.watchLobby(lobbyThread, () => { expiredLobbies += 1; }), true);
    const lobbyTimer = scheduled.at(-1);
    const lobbySession = game.get(lobbyThread);
    assert.equal(lobbySession.lobbyDeadlineAt, now + game.LOBBY_TIMEOUT_MS);
    assert.equal(lobbyTimer.delay, game.LOBBY_TIMEOUT_MS);

    lobbyTimer.callback();
    assert.equal(expiredLobbies, 0);
    assert.equal(game.get(lobbyThread).status, "waiting");
    now = lobbySession.lobbyDeadlineAt;
    // Rescheduling produces a fresh Rust timeout ticket and deadline.
    assert.equal(game.watchLobby(lobbyThread, () => { expiredLobbies += 1; }), true);
    const finalLobbyTimer = scheduled.at(-1);
    now = game.get(lobbyThread).lobbyDeadlineAt;
    finalLobbyTimer.callback();
    assert.equal(expiredLobbies, 1);
    assert.equal(game.get(lobbyThread).status, "ended");
  } finally {
    game.finish(turnThread);
    game.finish(lobbyThread);
    Date.now = originalNow;
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});

test("a cleared Caro turn timer cannot remove the replacement timer", () => {
  const threadId = "caro-stale-turn-timer";
  const originalSetTimeout = global.setTimeout;
  const originalClearTimeout = global.clearTimeout;
  const scheduled = [];
  global.setTimeout = (callback, delay) => {
    const timer = { callback, delay, cleared: false, unref() {} };
    scheduled.push(timer);
    return timer;
  };
  global.clearTimeout = timer => { if (timer) timer.cleared = true; };
  let expired = 0;

  try {
    game.startPvp(threadId, { uid: "host", name: "Host" });
    game.join(threadId, "guest", "Guest");
    assert.equal(game.watchTurn(threadId, () => { expired++; }), true);
    const oldTimer = scheduled.at(-1);

    assert.equal(game.move(threadId, "host", 136).ok, true);
    assert.equal(game.watchTurn(threadId, () => { expired++; }), true);
    const physicalWake = scheduled.at(-1);
    const newTimer = game.timers.get(threadId);

    oldTimer.callback();

    assert.equal(game.timers.get(threadId), newTimer,
      "an old callback must not delete the current turn timer");
    assert.equal(newTimer.cleared, false);
    assert.equal(physicalWake.cleared, false,
      "a stale physical wakeup must not cancel the replacement deadline");
    assert.equal(expired, 0);
  } finally {
    game.finish(threadId);
    global.setTimeout = originalSetTimeout;
    global.clearTimeout = originalClearTimeout;
  }
});


test("Caro score persistence converts storage failures into a recoverable result", async () => {
  const threadId = "caro-score-store-down";
  const created = game.startSolo(threadId, { uid: "player", name: "Player", humanFirst: true });
  assert.equal(created.ok, true);
  const score = await caroCommand._test.updateCaroStats({
    async getData() { throw new Error("database offline"); },
    async setData() { throw new Error("should not write"); }
  }, created.session.players.X, "solo", "win");
  assert.equal(score, null, "a temporary DB failure must not escape the score helper");
  game.finish(threadId);
});


test("Caro bare command opens a mode menu and a plain 1 starts Solo", async () => {
  const threadId = "caro-menu-select-" + Date.now();
  const uid = "caro-menu-player";
  const originalConfig = global.config;
  const originalRender = workerRender.renderCanvas;
  const sent = [];
  let messageId = 0;
  workerRender.renderCanvas = async () => "/tmp/caro-menu-test-preview.png";
  global.config = { ...(originalConfig || {}), prefix: "/", allow_self_command: false };

  const api = {
    async sendMessage(payload, targetThreadId, type) {
      sent.push({ payload, threadId: targetThreadId, type });
      const id = ++messageId;
      return { message: { msgId: id, cliMsgId: "caro-menu-" + id }, attachment: [] };
    },
    async undo() { return { success: true }; }
  };
  const event = {
    threadId,
    type: 2,
    data: { uidFrom: uid, dName: "Caro Menu Player", content: "" }
  };
  const Threads = {
    getCachedData() { return { data: {} }; },
    async getData() { return { data: {} }; }
  };

  try {
    await caroCommand.run({ args: [], api, event, Users: {}, Threads });
    assert.match(sent[0].payload.msg, /1️⃣ ĐẤU VỚI AI/);
    assert.match(sent[0].payload.msg, /2️⃣ ĐẤU PvP/);
    assert.equal(caroCommand._test.hasPendingModeSelection(threadId, uid), true);

    await caroCommand.handleIncoming({
      api,
      event: { ...event, data: { ...event.data, content: "1" } },
      isSelf: false,
      Users: {},
      Threads
    });

    const session = game.get(threadId);
    assert.ok(session, "choosing 1 should create the solo session");
    assert.equal(session.mode, "solo");
    assert.equal(session.players.X.uid, uid);
    assert.equal(session.moves, 0);
    assert.equal(caroCommand._test.hasPendingModeSelection(threadId, uid), false);
    assert.ok(sent.length >= 2, "the selected mode should send the initial board");
    assert.match(sent.at(-1).payload.msg, /BẮT ĐẦU CARO SOLO/);
  } finally {
    game.finish(threadId);
    caroCommand._test.clearModeSelection(threadId, uid);
    workerRender.renderCanvas = originalRender;
    if (originalConfig === undefined) delete global.config;
    else global.config = originalConfig;
  }
});

test("Caro accepts the bot account's own cell input when allow_self_command is enabled", async () => {
  const threadId = "caro-self-cell-" + Date.now();
  const uid = "same-bot-test-account";
  const originalConfig = global.config;
  const originalRender = workerRender.renderCanvas;
  const sent = [];
  let messageId = 0;
  workerRender.renderCanvas = async () => "/tmp/caro-self-cell-preview.png";
  global.config = { ...(originalConfig || {}), prefix: "/", allow_self_command: true };
  game.startSolo(threadId, { uid, name: "Bot/Test Account", symbol: "X", humanFirst: true });

  const api = {
    async sendMessage(payload, targetThreadId, type) {
      sent.push({ payload, threadId: targetThreadId, type });
      const id = ++messageId;
      return { message: { msgId: id, cliMsgId: "caro-self-" + id }, attachment: [] };
    },
    async undo() { return { success: true }; }
  };
  const Threads = {
    getCachedData() { return { data: {} }; },
    async getData() { return { data: {} }; }
  };

  try {
    await caroCommand.handleIncoming({
      api,
      event: {
        threadId,
        type: 2,
        isSelf: true,
        data: { uidFrom: uid, dName: "Bot/Test Account", content: "1" }
      },
      isSelf: true,
      Users: {},
      Threads
    });

    const session = game.get(threadId);
    assert.equal(session.board[0], "X", "cell 1 must be placed by the human");
    assert.equal(session.moves, 2, "AI should answer immediately after the human move");
    assert.equal(session.turnUid, uid, "the turn should return to the human after the AI reply");
    assert.ok(sent.some(item => /CẬP NHẬT BÀN CỜ CARO/.test(item.payload.msg)));
  } finally {
    game.finish(threadId);
    workerRender.renderCanvas = originalRender;
    if (originalConfig === undefined) delete global.config;
    else global.config = originalConfig;
  }
});

test("Caro recalls an old card only when Zalo confirms undo succeeded", async () => {
  const threadId = "caro-recall-false-result";
  const target = { msgId: 7001, cliMsgId: "caro-undo-rejected" };
  caroCommand._test.rememberBoardResponse(threadId, { attachment: [target] });

  assert.equal(await caroCommand._test.recallPreviousBoard({
    async undo() { return { success: false }; }
  }, threadId, 2), false, "a false Zalo result must remain pending for retry");

  let attempts = 0;
  assert.equal(await caroCommand._test.recallPreviousBoard({
    async undo() { attempts += 1; return { success: true }; }
  }, threadId, 2), true);
  assert.equal(attempts, 1);
});


test("Caro stop replaces the old live board with a final cancelled card", async () => {
  const threadId = "caro-stop-recall-" + Date.now();
  const uid = "caro-stop-owner";
  const originalRender = workerRender.renderCanvas;
  const sent = [];
  const undone = [];
  let nextId = 8000;
  workerRender.renderCanvas = async () => "/tmp/caro-stop-recall.png";
  const created = game.startSolo(threadId, { uid, name: "Owner", humanFirst: true });
  assert.equal(created.ok, true);
  caroCommand._test.rememberBoardResponse(threadId, {
    attachment: [{ msgId: 7999, cliMsgId: "old-caro-live-board" }]
  });

  const api = {
    async sendMessage(payload, targetThreadId, type) {
      sent.push({ payload, threadId: targetThreadId, type });
      const id = ++nextId;
      return { message: { msgId: id, cliMsgId: "caro-stop-" + id }, attachment: [] };
    },
    async undo(payload, targetThreadId, type) {
      undone.push({ payload, threadId: targetThreadId, type });
      return { success: true };
    }
  };

  try {
    await caroCommand.handleIncoming({
      api,
      event: { threadId, type: 2, data: { uidFrom: uid, content: "stop" } },
      isSelf: false,
      Users: {}
    });

    assert.equal(game.get(threadId), null, "the cancelled room should be removed");
    assert.equal(sent.length, 1, "the cancellation should replace the old board with one final card");
    assert.match(sent[0].payload.msg, /CARO ĐÃ HỦY/);
    assert.match(sent[0].payload.msg, /Không cộng\/trừ sao/);
    assert.deepEqual(undone, [{
      payload: { msgId: 7999, cliMsgId: "old-caro-live-board" },
      threadId,
      type: 2
    }]);
  } finally {
    game.finish(threadId);
    workerRender.renderCanvas = originalRender;
  }
});

test("Caro leaving a waiting PvP lobby replaces the old board card", async () => {
  const threadId = "caro-leave-lobby-recall-" + Date.now();
  const uid = "caro-lobby-owner";
  const originalRender = workerRender.renderCanvas;
  const sent = [];
  const undone = [];
  let nextId = 8100;
  workerRender.renderCanvas = async () => "/tmp/caro-lobby-leave.png";
  const created = game.startPvp(threadId, { uid, name: "Lobby Owner" });
  assert.equal(created.ok, true);
  caroCommand._test.rememberBoardResponse(threadId, {
    attachment: [{ msgId: 8099, cliMsgId: "old-caro-lobby-board" }]
  });

  const api = {
    async sendMessage(payload, targetThreadId, type) {
      sent.push({ payload, threadId: targetThreadId, type });
      const id = ++nextId;
      return { message: { msgId: id, cliMsgId: "caro-lobby-end-" + id }, attachment: [] };
    },
    async undo(payload, targetThreadId, type) {
      undone.push({ payload, threadId: targetThreadId, type });
      return { success: true };
    }
  };

  try {
    await caroCommand.handleIncoming({
      api,
      event: { threadId, type: 2, data: { uidFrom: uid, content: "leave" } },
      isSelf: false,
      Users: {}
    });

    assert.equal(game.get(threadId), null);
    assert.equal(sent.length, 1);
    assert.match(sent[0].payload.msg, /PHÒNG CARO ĐÃ HỦY/);
    assert.deepEqual(undone.map(item => item.payload), [
      { msgId: 8099, cliMsgId: "old-caro-lobby-board" }
    ]);
  } finally {
    game.finish(threadId);
    workerRender.renderCanvas = originalRender;
  }
});


test("Caro ordinary chat skips the Rust session lookup", async () => {
  const originalGet = game.get;
  let getCalls = 0;
  game.get = function (...args) {
    getCalls += 1;
    return originalGet.apply(this, args);
  };

  try {
    const result = await caroCommand.handleIncoming({
      isSelf: false,
      Threads: {},
      event: {
        type: 1,
        threadId: "caro-ordinary-chat-prefilter",
        data: { uidFrom: "player-1", content: "chào mọi người" }
      }
    });
    assert.equal(result, false);
    assert.equal(getCalls, 0,
      "non-coordinate messages must exit before the Rust session lookup");
  } finally {
    game.get = originalGet;
  }
});

test("Caro event queue prefilter skips ordinary chat and preserves game controls", async () => {
  const threadId = "caro-event-queue-prefilter";
  const base = {
    isSelf: false,
    Threads: {},
    event: {
      type: 1,
      threadId,
      data: { uidFrom: "player-1", content: "chào cả nhóm" }
    }
  };

  assert.equal(caroCommand._test.shouldQueueIncoming(base), false);
  assert.equal(caroCommand._test.shouldQueueIncoming({
    ...base,
    event: { ...base.event, data: { ...base.event.data, content: "join caro" } }
  }), true);
  assert.equal(caroCommand._test.shouldQueueIncoming({
    ...base,
    event: { ...base.event, data: { ...base.event.data, content: "leave" } }
  }), true);
  assert.equal(caroCommand._test.shouldQueueIncoming({
    ...base,
    event: { ...base.event, data: { ...base.event.data, content: "001" } }
  }), true);
  assert.equal(await caroCommand.handleIncoming(base), false);
});

test("Caro safely ignores non-text object message payloads", async () => {
  const content = Object.create(null);
  const context = {
    isSelf: false,
    Threads: {},
    event: {
      type: 1,
      threadId: "caro-object-payload",
      data: { uidFrom: "player-1", content }
    }
  };

  await assert.doesNotReject(async () => {
    assert.equal(await caroCommand.handleIncoming(context), false);
  });
});

test("Caro reads text title from structured message payloads", async () => {
  const content = Object.assign(Object.create(null), { title: "1" });
  const context = {
    isSelf: false,
    Threads: {},
    event: {
      type: 1,
      threadId: "caro-object-title",
      data: { uidFrom: "player-1", content }
    }
  };

  await assert.doesNotReject(async () => {
    assert.equal(await caroCommand.handleIncoming(context), false);
  });
});

test("Caro safely ignores non-primitive Zalo sender identifiers", async () => {
  const invalidUid = Object.create(null);
  const context = {
    isSelf: false,
    Threads: {},
    event: {
      type: 1,
      threadId: "caro-object-sender-id",
      data: { uidFrom: invalidUid, content: "1" }
    }
  };

  await assert.doesNotReject(async () => {
    assert.equal(await caroCommand.handleIncoming(context), false);
  });
});


test("Caro game event safely handles a non-primitive Zalo display name", async () => {
  const sent = [];
  const malformedName = Object.create(null);
  const context = {
    api: {
      async sendMessage(payload) {
        sent.push(payload);
        return { ok: true };
      }
    },
    isSelf: false,
    Threads: { getCachedData: () => ({ data: {} }) },
    event: {
      type: 2,
      threadId: "caro-malformed-display-name",
      data: {
        uidFrom: "player-1",
        dName: malformedName,
        name: malformedName,
        content: "join caro"
      }
    }
  };

  await assert.doesNotReject(() => caroCommand.handleIncoming(context));
  assert.equal(sent.length, 1, "the game should return its normal no-room response");
});

test("Caro game event uses a safe default for a malformed configured prefix", async () => {
  const previous = global.config;
  try {
    global.config = { prefix: Object.create(null) };
    const result = await caroCommand.handleIncoming({
      isSelf: false,
      Threads: {},
      event: {
        type: 2,
        threadId: "caro-malformed-prefix",
        data: { uidFrom: "player-1", content: "hello" }
      }
    });
    assert.equal(result, false);
  } finally {
    if (previous === undefined) delete global.config;
    else global.config = previous;
  }
});


test("Caro Rust adapter updates only the changed session instead of listing every game", {
  skip: typeof game.getNativeDiagnostics !== "function" || !game.getNativeDiagnostics().active
}, () => {
  const original = nativeCore.tryCaroServiceOperation;
  let listCalls = 0;
  nativeCore.tryCaroServiceOperation = function(operation, payload) {
    if (operation === "list") listCalls += 1;
    return original.call(this, operation, payload);
  };

  const threadId = "caro-incremental-cache-" + Date.now();
  try {
    assert.equal(game.sessions instanceof Map, false,
      "the native branch must not keep a duplicate JavaScript Map");
    assert.equal(game.sessions.has(threadId), false);
    const created = game.startPvp(threadId, {
      uid: "cache-host", name: "Cache Host", now: 100
    });
    assert.equal(created.ok, true);
    assert.equal(game.sessions.get(threadId)?.status, "waiting");

    const joined = game.join(threadId, "cache-guest", "Cache Guest");
    assert.equal(joined.ok, true);
    assert.equal(game.sessions.get(threadId)?.status, "active");

    assert.equal(game.move(threadId, "cache-host", 1).ok, true);
    assert.equal(game.sessions.get(threadId)?.moves, 1);
    assert.equal(game.get(threadId)?.moves, 1);
    assert.equal(listCalls, 0, "game operations must not request the full Rust session list");

    assert.equal(game.finish(threadId), true);
    assert.equal(game.sessions.has(threadId), false);
    assert.equal(listCalls, 0);
  } finally {
    nativeCore.tryCaroServiceOperation = original;
    game.stop(threadId);
    game.finish(threadId);
  }
});

test("Caro Rust service owns PvP and Solo state transitions", {
  skip: typeof game.getNativeDiagnostics !== "function" || !game.getNativeDiagnostics().active
}, () => {
  const pvpThread = "caro-rust-pvp-state";
  const created = game.startPvp(pvpThread, {
    uid: "rust-host", name: "Rust Host", symbol: "O", now: 100
  });
  assert.equal(created.ok, true);
  assert.equal(created.session.status, "waiting");

  const joined = game.join(pvpThread, "rust-guest", "Rust Guest");
  assert.equal(joined.ok, true);
  assert.equal(joined.session.turnSymbol, "X");
  assert.equal(joined.session.turnUid, "rust-guest");

  assert.equal(game.move(pvpThread, "rust-host", 1).code, "NOT_TURN");
  assert.equal(game.move(pvpThread, "rust-guest", 1).ok, true);
  assert.equal(game.get(pvpThread).turnSymbol, "O");
  assert.equal(game.move(pvpThread, "rust-host", 2).ok, true);

  const resigned = game.resign(pvpThread, "rust-guest");
  assert.equal(resigned.ok, true);
  assert.equal(resigned.winnerSymbol, "O");
  assert.equal(game.finish(pvpThread), true);
  assert.equal(game.get(pvpThread), null);

  const soloThread = "caro-rust-solo-state";
  const solo = game.startSolo(soloThread, {
    uid: "rust-human", name: "Rust Human", symbol: "O", humanFirst: true
  });
  assert.equal(solo.ok, true);
  assert.equal(solo.session.turnUid, "rust-human");
  assert.equal(game.move(soloThread, "rust-human", 136).ok, true);
  assert.equal(game.botMove(soloThread).ok, true);
  assert.equal(game.get(soloThread).turnUid, "rust-human");
  assert.equal(game.finish(soloThread), true);
});


test("Caro command and incoming actions share a FIFO Rust lane per group", async () => {
  const threadQueue = require("../src/application/events/threadQueue");
  const threadId = "caro-rust-action-lane-" + process.pid;
  const order = [];
  let releaseFirst;
  const gate = new Promise(resolve => { releaseFirst = resolve; });

  const incoming = caroCommand._test.runCaroAction(
    { event: { threadId } },
    async () => {
      order.push("incoming:start");
      await gate;
      order.push("incoming:end");
    }
  );
  const command = caroCommand._test.runCaroAction(
    { event: { threadId } },
    async () => { order.push("command"); }
  );
  const otherGroup = caroCommand._test.runCaroAction(
    { event: { threadId: threadId + ":other" } },
    async () => { order.push("other-group"); }
  );

  await otherGroup;
  await new Promise(resolve => setImmediate(resolve));
  assert.deepEqual(order, ["incoming:start", "other-group"],
    "another group must proceed while this group's Caro action is active");

  releaseFirst();
  await Promise.all([incoming, command]);
  assert.deepEqual(order, [
    "incoming:start",
    "other-group",
    "incoming:end",
    "command"
  ], "command and incoming moves for one group must stay FIFO");

  const diagnostics = threadQueue.getNativeDiagnostics();
  if (diagnostics.active) {
    assert.equal(diagnostics.queuedThreads, 0);
    assert.equal(diagnostics.queuedTasks, 0);
  }
});
