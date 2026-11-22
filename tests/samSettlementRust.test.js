"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const native = require("../native");

test("Rust Sâm settlement and finish exports are active", t => {
  const diagnostics = native.getSamSettlementDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm settlement addon is not built or has been explicitly disabled");
    return;
  }
  assert.equal(diagnostics.active, true);
});

test("Rust Sâm settlement applies leftover, chop, and Bao 1 winner transfers", t => {
  const diagnostics = native.getSamSettlementDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm settlement addon is not built or has been explicitly disabled");
    return;
  }
  const room = {
    stake: 10,
    winnerUid: "p1",
    players: [{ uid: "p1", name: "One" }, { uid: "p2", name: "Two" }, { uid: "p3", name: "Three" }],
    hands: {
      p1: [],
      p2: [{ rank: 15 }, { rank: 3 }],
      p3: [{ rank: 4 }]
    },
    playedByUid: { p2: 1, p3: 0 },
    chopEvents: [{ from: "p2", to: "p3", amount: 150, reason: "chop-four-kind" }],
    baoOneViolations: [
      { from: "p2", to: "p1", amount: 60 },
      { from: "p3", to: "p2", amount: 70 }
    ],
    samStatus: null,
    samCallerUid: null,
    samBlockedByUid: null,
    whiteHand: null
  };
  const result = native.trySamCalculateSettlement(room, 1234);
  assert.equal(result.used, true);
  assert.equal(result.value.calculatedAt, 1234);
  assert.ok(result.value.transfers.some(row => row.reason === "leftover-heo-quad-cong" && row.from === "p2" && row.amount === 160));
  assert.ok(result.value.transfers.some(row => row.reason === "chop-four-kind" && row.from === "p2" && row.to === "p3" && row.amount === 150));
  assert.ok(result.value.transfers.some(row => row.reason === "bao-one-penalty" && row.from === "p2" && row.to === "p1" && row.amount === 60));
  assert.ok(!result.value.transfers.some(row => row.reason === "bao-one-penalty" && row.to === "p2"));
});

test("Rust Sâm finish resolves Báo Sâm and builds the same ordered results", t => {
  const diagnostics = native.getSamSettlementDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust Sâm settlement addon is not built or has been explicitly disabled");
    return;
  }
  const room = {
    status: "playing",
    threadId: "sam-rust-finish",
    id: "12345",
    players: [{ uid: "p1", name: "One" }, { uid: "p2", name: "Two" }],
    hands: { p1: [], p2: [{ rank: 3 }] },
    finishOrder: [],
    turnUid: "p2",
    stake: 10,
    playedByUid: { p2: 1 },
    chopEvents: [],
    baoOneViolations: [],
    whiteHand: null,
    samCallerUid: "p1",
    samCallerHasPlayed: true,
    samStatus: "called",
    samBlockedByUid: null
  };
  const result = native.trySamFinishRoom(room, "p1", "normal", 9876);
  assert.equal(result.used, true);
  assert.equal(result.value.room.status, "finished");
  assert.equal(result.value.room.finishedAt, 9876);
  assert.equal(result.value.room.turnUid, null);
  assert.equal(result.value.room.samStatus, "success");
  assert.equal(result.value.room.finishOrder[0], "p1");
  assert.equal(result.value.room.results[0].place, 1);
  assert.equal(result.value.room.settlement.transfers[0].reason, "bao-sam-success-20x");
});
