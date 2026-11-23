"use strict";

const assert = require("node:assert/strict");
const test = require("node:test");
const { flushUntilRevision } = require("../src/infrastructure/storage/flushBarrier");

test("flush barrier waits out an older in-flight snapshot then persists its target", async () => {
  let current = 2;
  let persisted = 0;
  let calls = 0;
  let releaseOlderFlush;
  const olderFlush = new Promise(resolve => { releaseOlderFlush = resolve; });

  const pending = flushUntilRevision({
    targetRevision: 2,
    currentRevision: () => current,
    persistedRevision: () => persisted,
    flushSnapshot: async target => {
      calls++;
      assert.equal(target, 2);
      if (calls === 1) {
        // Simulate flushSnapshot joining a previously-started automatic
        // flush which only captured revision 1.
        await olderFlush;
        persisted = 1;
        return true;
      }
      persisted = target;
      return true;
    }
  });

  releaseOlderFlush();
  assert.equal(await pending, 2);
  assert.equal(calls, 2);
  assert.equal(persisted, current);
});

test("flush barrier rejects a target that has not reached the worker", async () => {
  let calls = 0;
  await assert.rejects(
    flushUntilRevision({
      targetRevision: 3,
      currentRevision: () => 2,
      persistedRevision: () => 0,
      flushSnapshot: async () => { calls++; }
    }),
    /ahead of applied revision 2/
  );
  assert.equal(calls, 0);
});

test("flush barrier rejects invalid revisions and non-advancing flushes", async () => {
  const base = {
    currentRevision: () => 4,
    persistedRevision: () => 0,
    flushSnapshot: async () => true
  };

  await assert.rejects(
    flushUntilRevision({ ...base, targetRevision: -1 }),
    /non-negative safe integer/
  );
  await assert.rejects(
    flushUntilRevision({ ...base, targetRevision: 1.5 }),
    /non-negative safe integer/
  );
  await assert.rejects(
    flushUntilRevision({ ...base, targetRevision: 2 }),
    /without advancing/
  );
});

test("flush barrier returns immediately when the requested revision is already durable", async () => {
  let calls = 0;
  const result = await flushUntilRevision({
    targetRevision: 4,
    currentRevision: () => 5,
    persistedRevision: () => 4,
    flushSnapshot: async () => { calls++; }
  });
  assert.equal(result, 4);
  assert.equal(calls, 0);
});
