"use strict";

const assert = require("node:assert/strict");
const fs = require("node:fs");
const os = require("node:os");
const path = require("node:path");
const test = require("node:test");
const native = require("../native");
const { JsonStore } = require("../src/infrastructure/storage");

function tempFile() {
  const directory = fs.mkdtempSync(path.join(os.tmpdir(), "johntran-flush-sync-"));
  return { directory, file: path.join(directory, "store.json") };
}

function clearStoreTimer(store) {
  if (store.flushTimer) clearTimeout(store.flushTimer);
  store.flushTimer = null;
}

test("JsonStore flushSync uses the Rust atomic writer when the native export is available", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust atomic writer addon is not built or has been explicitly disabled");
    return;
  }

  const oldWorkerSetting = process.env.JT_JSON_WRITER_WORKER;
  const oldSchemaSetting = process.env.JT_RUST_STORAGE_SCHEMA;
  const originalOperation = native.tryStorageSchemaOperation;
  const { directory, file } = tempFile();
  let rustCalls = 0;
  process.env.JT_JSON_WRITER_WORKER = "0";

  try {
    const store = new JsonStore(file, ["Users"]);
    assert.equal(store.writerWorker, null);
    native.tryStorageSchemaOperation = function (operation, args) {
      if (operation === "storage_write_atomic") rustCalls++;
      return originalOperation.call(this, operation, args);
    };

    store.set("Users", "userId", "rust-flush", { balance: 99 });
    assert.equal(store.flushSync(), true);
    assert.equal(rustCalls, 1);
    assert.equal(store.getOperationalStatus().pendingFlush, false);

    const persisted = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(persisted.Users["rust-flush"].data.balance, 99);
  } finally {
    native.tryStorageSchemaOperation = originalOperation;
    if (oldWorkerSetting === undefined) delete process.env.JT_JSON_WRITER_WORKER;
    else process.env.JT_JSON_WRITER_WORKER = oldWorkerSetting;
    if (oldSchemaSetting === undefined) delete process.env.JT_RUST_STORAGE_SCHEMA;
    else process.env.JT_RUST_STORAGE_SCHEMA = oldSchemaSetting;
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("JsonStore flushSync serializes through Rust without main-thread JSON.stringify", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust storage serializer addon is not built or has been explicitly disabled");
    return;
  }

  const oldWorkerSetting = process.env.JT_JSON_WRITER_WORKER;
  const { directory, file } = tempFile();
  const originalStringify = JSON.stringify;
  const originalOperation = native.tryStorageSchemaOperation;
  let nativeSerializerCalls = 0;
  let jsStringifyCalls = 0;
  process.env.JT_JSON_WRITER_WORKER = "0";

  try {
    const store = new JsonStore(file, ["Users"]);
    native.tryStorageSchemaOperation = function (operation, args) {
      if (operation === "storage_serialize_store_pretty") nativeSerializerCalls++;
      return originalOperation.call(this, operation, args);
    };
    JSON.stringify = function (...args) {
      jsStringifyCalls++;
      return originalStringify.apply(this, args);
    };

    store.set("Users", "userId", "rust-serializer", {
      balance: 99,
      label: "Hà Tĩnh"
    });
    assert.equal(store.flushSync(), true);
  } finally {
    JSON.stringify = originalStringify;
    native.tryStorageSchemaOperation = originalOperation;
    if (oldWorkerSetting === undefined) delete process.env.JT_JSON_WRITER_WORKER;
    else process.env.JT_JSON_WRITER_WORKER = oldWorkerSetting;
  }

  assert.equal(nativeSerializerCalls, 1);
  assert.equal(jsStringifyCalls, 0);
  const persisted = JSON.parse(fs.readFileSync(file, "utf8"));
  assert.equal(persisted.Users["rust-serializer"].data.balance, 99);
  assert.equal(persisted.Users["rust-serializer"].data.label, "Hà Tĩnh");
  fs.rmSync(directory, { recursive: true, force: true });
});

test("JsonStore flushSync preserves custom toJSON through the compatibility serializer", t => {
  const diagnostics = native.getStorageSchemaDiagnostics?.();
  if (!diagnostics?.active) {
    t.skip("Rust storage serializer addon is not built or has been explicitly disabled");
    return;
  }

  const oldWorkerSetting = process.env.JT_JSON_WRITER_WORKER;
  const { directory, file } = tempFile();
  process.env.JT_JSON_WRITER_WORKER = "0";
  try {
    const store = new JsonStore(file, ["Users"]);
    store.set("Users", "userId", "custom-json", {
      toJSON() { return { balance: 77, source: "custom-toJSON" }; }
    });
    assert.equal(store.flushSync(), true);
    const persisted = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(persisted.Users["custom-json"].data.balance, 77);
    assert.equal(persisted.Users["custom-json"].data.source, "custom-toJSON");
  } finally {
    if (oldWorkerSetting === undefined) delete process.env.JT_JSON_WRITER_WORKER;
    else process.env.JT_JSON_WRITER_WORKER = oldWorkerSetting;
    fs.rmSync(directory, { recursive: true, force: true });
  }
});

test("JsonStore flushSync keeps the Node fallback when Rust storage is disabled", () => {
  const oldWorkerSetting = process.env.JT_JSON_WRITER_WORKER;
  const oldSchemaSetting = process.env.JT_RUST_STORAGE_SCHEMA;
  const { directory, file } = tempFile();
  process.env.JT_JSON_WRITER_WORKER = "0";
  process.env.JT_RUST_STORAGE_SCHEMA = "0";

  try {
    const store = new JsonStore(file, ["Threads"]);
    assert.equal(store.writerWorker, null);
    store.set("Threads", "threadId", "js-fallback", { bot_enabled: true });
    assert.equal(store.flushSync(), true);

    const persisted = JSON.parse(fs.readFileSync(file, "utf8"));
    assert.equal(persisted.Threads["js-fallback"].data.bot_enabled, true);
    assert.equal(store.getOperationalStatus().pendingFlush, false);
  } finally {
    if (oldWorkerSetting === undefined) delete process.env.JT_JSON_WRITER_WORKER;
    else process.env.JT_JSON_WRITER_WORKER = oldWorkerSetting;
    if (oldSchemaSetting === undefined) delete process.env.JT_RUST_STORAGE_SCHEMA;
    else process.env.JT_RUST_STORAGE_SCHEMA = oldSchemaSetting;
    fs.rmSync(directory, { recursive: true, force: true });
  }
});
