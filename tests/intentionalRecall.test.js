"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const previousNativeSetting = process.env.JT_RUST_INTENTIONAL_RECALL;
process.env.JT_RUST_INTENTIONAL_RECALL = "1";
const intentionalRecall = require("../core/runtime/intentionalRecall");
if (previousNativeSetting === undefined) delete process.env.JT_RUST_INTENTIONAL_RECALL;
else process.env.JT_RUST_INTENTIONAL_RECALL = previousNativeSetting;

const {
  INTENTIONAL_RECALL_TTL_MS,
  rememberIntentionalRecall,
  forgetIntentionalRecall,
  isIntentionalRecall,
  recallIntentionally,
  getNativeDiagnostics,
  _test
} = intentionalRecall;

test.afterEach(() => _test.clear());

test("intentional recall is matched by group and original cliMsgId only", () => {
  rememberIntentionalRecall("group-a", { cliMsgId: "message-1", msgId: "msg-1" }, "caro", 1000);
  assert.equal(isIntentionalRecall({
    threadId: "group-a",
    data: { content: { cliMsgId: "message-1" } }
  }, 1001), true);
  assert.equal(isIntentionalRecall({
    threadId: "group-b",
    data: { content: { cliMsgId: "message-1" } }
  }, 1001), false);
  assert.equal(isIntentionalRecall({
    threadId: "group-a",
    data: { content: { cliMsgId: "another-message" } }
  }, 1001), false);
});

test("intentional recall markers expire at the exact TTL boundary", () => {
  rememberIntentionalRecall("group-a", { cliMsgId: "message-2" }, "tlmn", 5000);
  assert.equal(isIntentionalRecall({
    threadId: "group-a",
    data: { content: { cliMsgId: "message-2" } }
  }, 5000 + INTENTIONAL_RECALL_TTL_MS - 1), true);
  assert.equal(isIntentionalRecall({
    threadId: "group-a",
    data: { content: { cliMsgId: "message-2" } }
  }, 5000 + INTENTIONAL_RECALL_TTL_MS), false);
});

test("forget removes a marker from both native and fallback cache paths", () => {
  const keys = rememberIntentionalRecall("group-a", { cliMsgId: "message-3" }, "anti", 6000);
  assert.equal(keys.length, 1);
  forgetIntentionalRecall(keys);
  assert.equal(isIntentionalRecall({
    threadId: "group-a",
    data: { content: { cliMsgId: "message-3" } }
  }, 6001), false);
});

test("Rust-backed Anti-Recall uses the inclusive TTL lookup when the addon is available", t => {
  if (!getNativeDiagnostics().active) {
    t.skip("Rust LRU manager is not active");
    return;
  }
  rememberIntentionalRecall("group-rust", { cliMsgId: "native-boundary" }, "caro", 100);
  assert.equal(isIntentionalRecall({
    threadId: "group-rust",
    data: { content: { cliMsgId: "native-boundary" } }
  }, 100 + INTENTIONAL_RECALL_TTL_MS - 1), true);
  assert.equal(isIntentionalRecall({
    threadId: "group-rust",
    data: { content: { cliMsgId: "native-boundary" } }
  }, 100 + INTENTIONAL_RECALL_TTL_MS), false);
});

test("recallIntentionally calls Zalo once and keeps a suppression marker for the callback", async () => {
  const calls = [];
  const api = {
    async undo(message, threadId, type) {
      calls.push({ message, threadId, type });
      return { success: true };
    }
  };
  await recallIntentionally(api, { msgId: "msg-3", cliMsgId: "cli-3" }, "group-c", 1, "noitu");
  assert.deepEqual(calls, [{
    message: { msgId: "msg-3", cliMsgId: "cli-3" },
    threadId: "group-c",
    type: 1
  }]);
  assert.equal(isIntentionalRecall({
    threadId: "group-c",
    data: { content: { cliMsgId: "cli-3" } }
  }), true);
});

test("failed intentional API recalls remove the suppression marker", async () => {
  const api = { async undo() { throw new Error("simulated undo failure"); } };
  await assert.rejects(
    recallIntentionally(api, { cliMsgId: "fail-1" }, "group-f", 1),
    /simulated undo failure/
  );
  assert.equal(isIntentionalRecall({
    threadId: "group-f",
    data: { cliMsgId: "fail-1" }
  }), false);
});
