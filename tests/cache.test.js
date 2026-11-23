"use strict";
const test = require("node:test");
const assert = require("node:assert/strict");
const { LRUCache } = require("../core/cache/lru");

test("remember collapses concurrent cache misses into one loader", async () => {
  const cache = new LRUCache({ max: 10, ttl: 1000 });
  let calls = 0, release;
  const gate = new Promise((resolve) => { release = resolve; });
  const loader = async () => { calls++; await gate; return { value: 42 }; };
  const first = cache.remember("profile:1", loader);
  const second = cache.remember("profile:1", loader);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(calls, 1);
  release();
  const [a, b] = await Promise.all([first, second]);
  assert.deepEqual(a, { value: 42 });
  assert.equal(a, b);
  assert.deepEqual(await cache.remember("profile:1", loader), { value: 42 });
  assert.equal(calls, 1);
});

test("remember clears in-flight marker after loader rejection and can retry", async () => {
  const cache = new LRUCache();
  await assert.rejects(cache.remember("retry", async () => { throw new Error("temporary"); }), /temporary/);
  assert.equal(await cache.remember("retry", async () => "recovered"), "recovered");
});

test("Rust LRU metadata preserves JS payload identity and eviction order", t => {
  const cache = new LRUCache({ max: 2, ttl: 1_000 });
  if (!cache.nativeEnabled) {
    t.skip("Rust LRU cache manager is not built or has been disabled");
    return;
  }

  const first = { nested: { value: 1 } };
  const second = { nested: { value: 2 } };
  const third = { nested: { value: 3 } };
  cache.set("a", first);
  cache.set("b", second);
  assert.equal(cache.get("a"), first);
  cache.set("c", third);

  assert.equal(cache.get("b"), undefined);
  assert.equal(cache.get("a"), first);
  assert.equal(cache.get("c"), third);
  assert.deepEqual(cache.stats(), {
    size: 2,
    max: 2,
    ttl: 1_000,
    hits: 3,
    misses: 1,
    hitRate: "0.75"
  });
});

test("Rust LRU manager keeps the exact expiry boundary and prune semantics", t => {
  const cache = new LRUCache({ max: 2, ttl: 10 });
  if (!cache.nativeEnabled) {
    t.skip("Rust LRU cache manager is not built or has been disabled");
    return;
  }

  const originalNow = Date.now;
  let now = 100;
  Date.now = () => now;
  try {
    cache.set("expires-at-110", "value");
    now = 110;
    assert.equal(cache.get("expires-at-110"), "value",
      "has/get expires only when expiresAt is strictly less than now");
    assert.equal(cache.pruneExpired(), 1,
      "pruneExpired removes entries whose expiresAt is equal to now");
    assert.equal(cache.get("expires-at-110"), undefined);
  } finally {
    Date.now = originalNow;
  }
});

test("LRU supports explicit timestamps with the same native and JavaScript TTL boundaries", () => {
  const cache = new LRUCache({ max: 2, ttl: 10 });
  cache.set("live-at-boundary", "value", 10, 100);
  assert.equal(cache.has("live-at-boundary", 110), true);
  assert.equal(cache.get("live-at-boundary", 110), "value");
  assert.equal(cache.get("live-at-boundary", 111), undefined);

  cache.set("prune-at-boundary", "value", 10, 200);
  assert.equal(cache.pruneExpired(210), 1);
  assert.equal(cache.get("prune-at-boundary", 210), undefined);
});

test("Rust LRU can be disabled without changing the JavaScript fallback", () => {
  const previous = process.env.JT_RUST_LRU_CACHE;
  process.env.JT_RUST_LRU_CACHE = "0";
  try {
    const cache = new LRUCache({ max: 1, ttl: 1_000 });
    assert.equal(cache.nativeEnabled, false);
    cache.set("a", 1);
    cache.set("b", 2);
    assert.equal(cache.get("a"), undefined);
    assert.equal(cache.get("b"), 2);
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_LRU_CACHE;
    else process.env.JT_RUST_LRU_CACHE = previous;
  }
});

test("LRU cache still evicts oldest entry and respects TTL", async () => {
  const cache = new LRUCache({ max: 2, ttl: 10 });
  cache.set("a", 1); cache.set("b", 2); cache.get("a"); cache.set("c", 3);
  assert.equal(cache.get("b"), undefined);
  assert.equal(cache.get("a"), 1);
  await new Promise((resolve) => setTimeout(resolve, 15));
  assert.equal(cache.get("a"), undefined);
});
