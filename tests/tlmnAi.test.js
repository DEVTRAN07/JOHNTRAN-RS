"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const game = require("../core/runtime/services/games/tlmnService");
const engine = require("../core/games/tlmnEngine");
const command = require("../plugins/commands/tlmn");

function addPracticeBots(threadId, room) {
  for (let index = 1; index <= 3; index += 1) {
    const joined = game.join(threadId, room.id, {
      uid: "tlmn-ai:" + room.id + ":" + index,
      name: "AI " + index,
      ai: true
    });
    assert.equal(joined.ok, true);
  }
}

test("TLMN practice room persists its practice flag and AI seat metadata", () => {
  const groupId = "tlmn-ai-restore-test";
  const created = game.create(groupId, { uid: "human", name: "Admin" }, {
    practice: true,
    practiceWinnerUid: "human"
  });
  assert.equal(created.ok, true);
  addPracticeBots(groupId, created.room);

  const saved = game.serialize(game.get(groupId));
  assert.equal(saved.practice, true);
  assert.equal(saved.practiceWinnerUid, "human");
  assert.equal(saved.players.filter(player => player.ai).length, 3);

  game.removeRoom(groupId);
  const restored = game.restore(saved);
  assert.ok(restored);
  assert.equal(restored.practice, true);
  assert.equal(restored.practiceWinnerUid, "human");
  assert.equal(restored.players.filter(player => player.ai).length, 3);
  game.removeRoom(groupId);
});

test("TLMN AI opening selection is legal without forcing 3 of spades", () => {
  const groupId = "tlmn-ai-opening-test";
  const created = game.create(groupId, { uid: "human", name: "Admin" }, { practice: true });
  addPracticeBots(groupId, created.room);
  const started = game.start(groupId, "human", () => 0.37);
  assert.equal(started.ok, true);
  const room = game.get(groupId);
  const uid = room.players.find(player => player.ai).uid;
  const hand = room.hands[uid];
  const move = command._test.chooseAiMove({ ...room, playedCount: 0, currentCombo: null }, uid);
  assert.ok(move);
  const parsed = engine.parsePlayText(hand, move.input);
  assert.equal(parsed.ok, true);
  assert.equal(engine.validatePlay(hand, parsed.cards, null).ok, true);
  game.removeRoom(groupId);
});

test("TLMN AI answers a single with the lowest legal higher card", () => {
  const hand = [
    { rank: 3, suit: "b", id: "3b" },
    { rank: 11, suit: "r", id: "11r" },
    { rank: 15, suit: "c", id: "15c" }
  ];
  const room = {
    playedCount: 1,
    currentCombo: {
      type: "single",
      length: 1,
      mainRank: 10,
      cards: [{ rank: 10, suit: "b", id: "10b" }]
    },
    hands: { cpu: hand }
  };
  const move = command._test.chooseAiMove(room, "cpu");
  assert.ok(move);
  assert.equal(move.cards.length, 1);
  assert.equal(move.cards[0].rank, 11);
  assert.equal(engine.validatePlay(hand, move.cards, room.currentCombo).ok, true);
});

test("TLMN AI passes when it cannot beat the current single", () => {
  const room = {
    playedCount: 1,
    currentCombo: {
      type: "single",
      length: 1,
      mainRank: 15,
      cards: [{ rank: 15, suit: "b", id: "15b" }]
    },
    hands: {
      cpu: [
        { rank: 3, suit: "b", id: "3b" },
        { rank: 4, suit: "r", id: "4r" },
        { rank: 8, suit: "c", id: "8c" }
      ]
    }
  };
  assert.equal(command._test.chooseAiMove(room, "cpu"), null);
});

test("TLMN practice gives Admin a strong hand without a white-hand pattern", () => {
  const groupId = "tlmn-ai-admin-strong-hand";
  const created = game.create(groupId, { uid: "admin", name: "Admin" }, {
    practice: true,
    practiceWinnerUid: "admin"
  });
  assert.equal(created.ok, true);
  addPracticeBots(groupId, created.room);
  const started = game.start(groupId, "admin", () => 0.73);
  assert.equal(started.ok, true);

  const room = game.get(groupId);
  const hand = room.hands.admin;
  assert.equal(engine.detectWhiteHand(hand), null, "the Admin practice hand must not qualify as ăn trắng");
  assert.equal(room.turnUid, "admin");
  assert.equal(hand.length, 13);
  assert.ok(hand.some(card => card.id === "3b"));
  assert.equal(hand.filter(card => card.rank === 15).length, 3);
  assert.equal(hand.filter(card => card.rank === 14).length, 3);
  assert.equal(hand.filter(card => card.rank === 13).length, 2);
  assert.equal(hand.filter(card => card.rank === 12).length, 2);
  assert.equal(hand.filter(card => card.rank === 11).length, 2);
  const pairUnits = [...new Set(hand.map(card => card.rank))]
    .reduce((sum, rank) => sum + Math.floor(hand.filter(card => card.rank === rank).length / 2), 0);
  assert.equal(pairUnits, 5, "practice hand must stay below the common six-pair white hand");

  const aiUid = room.players.find(player => player.ai).uid;
  const aiHand = [
    { rank: 3, suit: "b", id: "3b" },
    { rank: 4, suit: "r", id: "4r" },
    { rank: 8, suit: "c", id: "8c" }
  ];
  const responseRoom = {
    practice: true,
    practiceWinnerUid: "admin",
    playedCount: 1,
    lastPlayerUid: "admin",
    currentCombo: {
      type: "single", length: 1, mainRank: 3, highSuit: 0,
      cards: [{ rank: 3, suit: "b", id: "3b" }]
    },
    hands: { [aiUid]: aiHand }
  };
  const response = command._test.chooseAiMove(responseRoom, aiUid);
  assert.ok(response, "AI must not automatically yield to Admin");
  assert.equal(engine.validatePlay(aiHand, response.cards, responseRoom.currentCombo).ok, true);
  assert.ok(response.cards.some(card => card.rank > 3));
  game.removeRoom(groupId);
});

test("TLMN Rust engine recognizes white-hand patterns", () => {
  const sixPairs = [3,4,5,6,7,8].flatMap(rank => [
    { rank, suit: "b", id: String(rank) + "b" },
    { rank, suit: "c", id: String(rank) + "c" }
  ]).concat([{ rank: 9, suit: "b", id: "9b" }]);
  assert.equal(engine.detectWhiteHand(sixPairs), "sixPairRun");

  const dragon = Array.from({ length: 12 }, (_, index) => {
    const rank = index + 3;
    return { rank, suit: "b", id: String(rank) + "b" };
  }).concat([{ rank: 15, suit: "c", id: "15c" }]);
  assert.equal(engine.detectWhiteHand(dragon), "dragonStraight");

  const fourTwos = [
    { rank: 15, suit: "b", id: "15b" },
    { rank: 15, suit: "ch", id: "15ch" },
    { rank: 15, suit: "r", id: "15r" },
    { rank: 15, suit: "c", id: "15c" },
    ...[3,4,5,6,7,8,9,10,11].map(rank => ({
      rank, suit: "b", id: String(rank) + "b"
    }))
  ];
  assert.equal(engine.detectWhiteHand(fourTwos), "fourTwos");
});
