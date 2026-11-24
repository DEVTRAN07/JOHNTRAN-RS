"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const {
  runThreadQueue,
  getNativeDiagnostics,
  queues
} = require("../src/application/events/threadQueue");

test("per-thread queue preserves FIFO and continues after a rejected callback", async () => {
  const order = [];
  const pending = [
    runThreadQueue("thread-queue-fifo", async () => {
      await new Promise(resolve => setImmediate(resolve));
      order.push("first");
    }),
    runThreadQueue("thread-queue-fifo", async () => {
      order.push("failed");
      throw new Error("expected callback failure");
    }),
    runThreadQueue("thread-queue-fifo", async () => {
      order.push("last");
      return "done";
    })
  ];

  await assert.rejects(pending[1], /expected callback failure/);
  await Promise.all([pending[0], pending[2]]);
  assert.deepEqual(order, ["first", "failed", "last"]);
  assert.equal(queues.has("thread-queue-fifo"), false);
});

test("different thread queues progress independently", async () => {
  let releaseFirst;
  const gate = new Promise(resolve => { releaseFirst = resolve; });
  const order = [];

  const first = runThreadQueue("thread-queue-independent-a", async () => {
    order.push("a-start");
    await gate;
    order.push("a-end");
  });
  const second = runThreadQueue("thread-queue-independent-a", async () => {
    order.push("a-next");
  });
  const other = runThreadQueue("thread-queue-independent-b", async () => {
    order.push("b");
  });

  await other;
  assert.deepEqual(order, ["a-start", "b"]);
  releaseFirst();
  await Promise.all([first, second]);
  assert.deepEqual(order, ["a-start", "b", "a-end", "a-next"]);
  assert.equal(queues.has("thread-queue-independent-a"), false);
  assert.equal(queues.has("thread-queue-independent-b"), false);
});

test("per-thread scheduler drains a burst without overlapping callbacks", async () => {
  const order = [];
  let active = 0;
  let peak = 0;
  const tasks = Array.from({ length: 250 }, (_, index) => runThreadQueue(
    "thread-queue-burst",
    async () => {
      active++;
      peak = Math.max(peak, active);
      if (index % 7 === 0) await new Promise(resolve => setImmediate(resolve));
      order.push(index);
      active--;
      return index;
    }
  ));

  assert.deepEqual(await Promise.all(tasks), Array.from({ length: 250 }, (_, index) => index));
  assert.deepEqual(order, Array.from({ length: 250 }, (_, index) => index));
  assert.equal(peak, 1);
  assert.equal(queues.has("thread-queue-burst"), false);

  const diagnostics = getNativeDiagnostics();
  if (diagnostics.active) {
    assert.equal(diagnostics.queuedThreads, 0);
    assert.equal(diagnostics.queuedTasks, 0);
  }
});

test("invalid queue calls reject without creating a lane", async () => {
  await assert.rejects(runThreadQueue("", async () => {}), /requires threadId and operation/);
  await assert.rejects(runThreadQueue("thread-queue-invalid", null), /requires threadId and operation/);
  assert.equal(queues.has("thread-queue-invalid"), false);
});
