"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const native = require("../native");

function tempStore() {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "johntran-native-writer-"));
  return { directory, file: path.join(directory, "store.json") };
}

test("Rust JSON writer owns load, mutation, count, serialization and atomic flush", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  const temporary = file + ".worker.tmp";
  try {
    fs.writeFileSync(file, JSON.stringify({
      Users: { legacy: { data: { balance: 10 }, extra: true } },
      Threads: { group: { data: { bot_enabled: true } } }
    }), "utf8");
    const writer = new native.NativeJsonStoreWriter(file, [
      "Users", "Threads", "Metrics", "BotStats", "MediaCache"
    ]);
    assert.equal(writer.entryCount(), 5);
    writer.applySet("Users", "fresh", { data: { balance: 99 }, source: "rust" });
    writer.applyDelete("Threads", "group");
    assert.equal(writer.flush(temporary), true);
    assert.equal(fs.existsSync(temporary), false);
    const saved = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(saved.Users.legacy.extra, true);
    assert.equal(saved.Users.fresh.data.balance, 99);
    assert.equal(saved.Users.fresh.source, "rust");
    assert.equal(saved.Threads.group, undefined);
    assert.deepEqual(saved.Metrics, {});
    assert.deepEqual(saved.BotStats, {});
    assert.deepEqual(saved.MediaCache, {});
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer applies sequenced mutations and advances persisted revision only after flush", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }

  const { directory, file } = tempStore();
  const temporary = file + ".worker.tmp";
  try {
    const writer = new native.NativeJsonStoreWriter(file, ["Users"]);
    assert.equal(writer.revision(), 0);
    assert.equal(writer.persistedRevision(), 0);

    assert.equal(writer.applySetSequenced("Users", "one", { balance: 10 }, 5), true);
    assert.equal(writer.revision(), 5);
    assert.equal(writer.applySetSequenced("Users", "stale", { balance: 99 }, 5), false);
    assert.equal(writer.applyDeleteSequenced("Users", "one", 4), false);
    assert.equal(writer.applyDeleteSequenced("Users", "one", 7), true);
    assert.equal(writer.applySetSequenced("Users", "latest", { balance: 42 }, 8), true);
    assert.equal(writer.revision(), 8);
    assert.equal(writer.persistedRevision(), 0);

    assert.equal(writer.flush(temporary), true);
    assert.equal(writer.persistedRevision(), 8);
    const persisted = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(persisted.Users.one, undefined);
    assert.deepEqual(persisted.Users.latest, { balance: 42 });
    assert.equal(persisted.Users.stale, undefined);
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer exports a snapshot for compatibility fallback", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  try {
    const writer = new native.NativeJsonStoreWriter(file, ["Users"]);
    writer.applySet("Users", "one", { displayName: "One" });
    const saved = JSON.parse(writer.exportSnapshot());
    assert.equal(saved.Users.one.displayName, "One");
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("Rust JSON writer rejects malformed store schemas without rewriting input", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active || typeof native.NativeJsonStoreWriter !== "function") {
    t.skip("Rust JSON writer manager is not built or has been explicitly disabled");
    return;
  }
  const { directory, file } = tempStore();
  try {
    fs.writeFileSync(file, JSON.stringify({ Users: [] }), "utf8");
    assert.throws(() => new native.NativeJsonStoreWriter(file, ["Users"]));
    assert.deepEqual(JSON.parse(fs.readFileSync(file, "utf8")), { Users: [] });
  } finally {
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
