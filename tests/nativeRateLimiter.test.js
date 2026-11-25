"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const { SlidingWindowLimiter } = require("../core/runtime/rateLimiter");
const rateLimiter = require("../core/runtime/rateLimiter");

test("Rust sliding-window limiter is mandatory for command admission", t => {
  const diagnostics = rateLimiter.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.enabled, true);
  assert.equal(diagnostics.active, true);
  assert.ok(new SlidingWindowLimiter()._native);
});

test("Rust sliding-window limiter enforces the per-user window", t => {
  if (!rateLimiter.getNativeDiagnostics().active) {
    t.skip("Rust rate limiter is unavailable");
    return;
  }
  const limiter = new SlidingWindowLimiter({ windowMs: 10000, max: 2 });
  assert.equal(limiter.allow("u1", 1000), true);
  assert.equal(limiter.allow("u1", 2000), true);
  assert.equal(limiter.allow("u1", 3000), false);
  assert.equal(limiter.allow("u2", 3000), true);
  assert.equal(limiter.allow(null, 3000), false);
  assert.equal(limiter.allow("", 3000), false);
  assert.equal(limiter.allow("u1", 12001), true);
});

test("Rust sliding-window limiter prunes in bounded rotating batches", t => {
  if (!rateLimiter.getNativeDiagnostics().active) {
    t.skip("Rust rate limiter is unavailable");
    return;
  }
  const limiter = new SlidingWindowLimiter({ windowMs: 1000, max: 1, maxKeys: 2000 });
  for (let index = 0; index < 700; index++) {
    assert.equal(limiter.allow("idle-" + index, 1000), true);
  }
  assert.equal(limiter.entries.size, 700);
  limiter.prune(2001);
  assert.equal(limiter.entries.size, 444);
  assert.ok(limiter.pruneIterator);
  limiter.prune(2001);
  assert.equal(limiter.entries.size, 188);
  limiter.prune(2001);
  assert.equal(limiter.entries.size, 0);
  assert.equal(limiter.pruneIterator, null);
});

test("Rust sliding-window limiter frees expired capacity before evicting live keys", t => {
  if (!rateLimiter.getNativeDiagnostics().active) {
    t.skip("Rust rate limiter is unavailable");
    return;
  }
  const limiter = new SlidingWindowLimiter({ windowMs: 1000, max: 1, maxKeys: 2 });
  limiter.allow("old-a", 1000);
  limiter.allow("old-b", 1000);
  assert.equal(limiter.allow("new-live", 5000), true);
  assert.equal(limiter.entries.has("old-a"), false);
  assert.equal(limiter.entries.has("old-b"), false);
  assert.equal(limiter.entries.has("new-live"), true);
  assert.equal(limiter.entries.size, 1);
});

test("Rust sliding-window limiter clear resets entries and prune cursor", t => {
  if (!rateLimiter.getNativeDiagnostics().active) {
    t.skip("Rust rate limiter is unavailable");
    return;
  }
  const limiter = new SlidingWindowLimiter({ windowMs: 1000, max: 1 });
  for (let index = 0; index < 400; index++) limiter.allow("cursor-" + index, 1000);
  limiter.prune(2001);
  assert.ok(limiter.pruneIterator);
  const operations = limiter.operations;
  limiter.clear();
  assert.equal(limiter.entries.size, 0);
  assert.equal(limiter.pruneIterator, null);
  assert.equal(limiter.operations, operations);
});

test("Rust limiter rejects invalid timestamps rather than switching to JavaScript", t => {
  if (!rateLimiter.getNativeDiagnostics().active) {
    t.skip("Rust rate limiter is unavailable");
    return;
  }
  const limiter = new SlidingWindowLimiter();
  assert.throws(() => limiter.allow("u1", "2001"), /finite non-negative number/);
  assert.throws(() => limiter.prune(Number.NaN), /finite non-negative number/);
});
