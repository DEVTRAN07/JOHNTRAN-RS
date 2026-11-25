"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const listenerPolicy = require("../core/runtime/listenerPolicy");
const listener = require("../core/listen");

function requireRust(t) {
  const diagnostics = listenerPolicy.getNativeDiagnostics();
  if (!diagnostics.active) {
    if (process.env.CI === "true") {
      assert.fail(
        "CI requires the Rust listener-policy addon: " +
        (diagnostics.lastError || diagnostics.loadError || "listener policy inactive")
      );
    }
    t.skip("Rust listener-policy addon is not built");
    return false;
  }
  return true;
}

test("Rust listener policy exports every command/event admission decision", t => {
  if (!requireRust(t)) return;
  const diagnostics = listenerPolicy.getNativeDiagnostics();
  for (const name of [
    "listenerShouldExecuteMessageCommand",
    "listenerShouldProcessUndoEvent",
    "listenerShouldCacheIncomingMessage",
    "listenerShouldReplayOldMessage",
    "listenerCanExecuteSelfCommand",
    "listenerComputeReconnectDelay"
  ]) {
    assert.ok(diagnostics.exports.includes(name), "missing Rust N-API export: " + name);
  }
});

test("Rust decides whether private-message commands are allowed", t => {
  if (!requireRust(t)) return;
  assert.equal(listenerPolicy.shouldAllowPrivateCommand(false, false), true);
  assert.equal(listenerPolicy.shouldAllowPrivateCommand(false, true), true);
  assert.equal(listenerPolicy.shouldAllowPrivateCommand(true, false), false);
  assert.equal(listenerPolicy.shouldAllowPrivateCommand(true, true), true);
  assert.equal(listenerPolicy.shouldAllowPrivateCommand(true, undefined), true,
    "missing configuration remains allowed, matching the strict-false legacy check");
});

test("Rust decides whether a received message may enter command execution", t => {
  if (!requireRust(t)) return;
  assert.equal(listenerPolicy.shouldExecuteMessageCommand(false), true);
  assert.equal(listenerPolicy.shouldExecuteMessageCommand(true), false);
  assert.equal(listenerPolicy.canExecuteSelfCommand(false, false), true);
  assert.equal(listenerPolicy.canExecuteSelfCommand(true, false), false);
  assert.equal(listenerPolicy.canExecuteSelfCommand(true, true), true);
});

test("Rust owns self-undo admission and self-authored message cache eligibility", t => {
  if (!requireRust(t)) return;
  assert.equal(listenerPolicy.shouldProcessUndoEvent(false, false), true);
  assert.equal(listenerPolicy.shouldProcessUndoEvent(true, false), false);
  assert.equal(listenerPolicy.shouldProcessUndoEvent(true, true), true);

  assert.equal(listenerPolicy.shouldCacheIncomingMessage(false, false, false), true);
  assert.equal(listenerPolicy.shouldCacheIncomingMessage(true, false, true), false);
  assert.equal(listenerPolicy.shouldCacheIncomingMessage(true, true, false), false);
  assert.equal(listenerPolicy.shouldCacheIncomingMessage(true, true, true), true);
});

test("Rust replay policy handles second/millisecond timestamps and the inclusive reconnect boundary", t => {
  if (!requireRust(t)) return;
  const reconnectSince = 1_700_000_010_000;
  assert.equal(listenerPolicy.shouldReplayOldMessage(1_700_000_005, reconnectSince), true);
  assert.equal(listenerPolicy.shouldReplayOldMessage(1_700_000_005_000, reconnectSince), true);
  assert.equal(listenerPolicy.shouldReplayOldMessage(1_700_000_004_999, reconnectSince), false);
  assert.equal(listenerPolicy.shouldReplayOldMessage(0, reconnectSince), false);
  assert.equal(listenerPolicy.shouldReplayOldMessage(-1, reconnectSince), false);
  assert.equal(listenerPolicy.shouldReplayOldMessage(Number.NaN, reconnectSince), false);
  assert.equal(listenerPolicy.shouldReplayOldMessage(1, Number.POSITIVE_INFINITY), false);

  assert.equal(listener.shouldReplayOldMessage({
    data: { ts: "1700000005" }
  }, reconnectSince), true);
});

test("Rust reconnect scheduler preserves exponential backoff, jitter and the configured cap", t => {
  if (!requireRust(t)) return;
  assert.equal(listener.computeReconnectDelay(1, 1000, 15000, 0.15, () => 0.5), 1075);
  assert.equal(listener.computeReconnectDelay(2, 1000, 15000, 0.15, () => 0.5), 2150);
  assert.equal(listener.computeReconnectDelay(5, 1000, 15000, 0.15, () => 0.5), 15000);
  assert.equal(listener.computeReconnectDelay(3, 1000, 15000, 2, () => 1.5), 6000);
});
