"use strict";
const test=require("node:test");
const assert=require("node:assert/strict");
const {STORE_SCHEMA_VERSION,STORE_TABLES,normalizeStoreData,countStoreRecords}=require("../src/infrastructure/storage/schema");
test("all runtime collections are declared centrally",()=>{
 assert.equal(STORE_SCHEMA_VERSION,1);
 assert.deepEqual(STORE_TABLES,["Users","Threads","Metrics","BotStats","MediaCache"]);
});
test("legacy records are preserved and missing collections are initialized",()=>{
 const users={u1:{userId:"u1",data:{balance:10},legacyField:true}};
 const threads={g1:{threadId:"g1",data:{bot_enabled:true}}};
 const result=normalizeStoreData({Users:users,Threads:threads});
 assert.equal(result.Users,users);
 assert.equal(result.Threads,threads);
 assert.deepEqual(result.Metrics,{});
 assert.deepEqual(result.BotStats,{});
 assert.deepEqual(result.MediaCache,{});
 assert.equal(result.Users.u1.legacyField,true);
 assert.equal(countStoreRecords(result),2);
});
test("Rust storage schema normalizer preserves legacy fields and JS object references", t => {
 const diagnostics = require("../native").getStorageSchemaDiagnostics?.();
 if (!diagnostics?.active) {
  t.skip("Rust storage schema addon is not built or has been explicitly disabled");
  return;
 }
 const users = { u1: { userId: "u1", data: { balance: 10 }, legacyField: true } };
 const threads = { g1: { threadId: "g1", data: { bot_enabled: true } } };
 const result = normalizeStoreData({ Users: users, Threads: threads, Ignored: { x: {} } });
 assert.equal(result.Users, users);
 assert.equal(result.Threads, threads);
 assert.deepEqual(result.Metrics, {});
 assert.deepEqual(result.BotStats, {});
 assert.deepEqual(result.MediaCache, {});
 assert.equal(result.Users.u1.legacyField, true);
 assert.equal(countStoreRecords(result), 2);
 assert.equal(countStoreRecords({ Users: [], Threads: { g1: {} } }), 1);
});

test("normalization retains the JS error for a non-plain table value", () => {
 const input = { Users: { u1: {} }, Threads: new Date(0) };
 assert.throws(
  () => normalizeStoreData(input),
  /Bảng Threads không phải object hợp lệ/
 );
});
test("Rust atomic writer replaces the target with its temporary sibling", t => {
 const native = require("../native");
 const diagnostics = native.getStorageSchemaDiagnostics?.();
 if (!diagnostics?.active) {
  t.skip("Rust storage writer addon is not built or has been explicitly disabled");
  return;
 }
 const fs = require("node:fs");
 const os = require("node:os");
 const path = require("node:path");
 const directory = fs.mkdtempSync(path.join(os.tmpdir(), "johntran-rust-writer-"));
 const target = path.join(directory, "store.json");
 const temporary = target + ".worker.tmp";
 try {
  fs.writeFileSync(target, "old-data", "utf8");
  const result = native.tryStorageSchemaOperation("storage_write_atomic", [
   target, temporary, '{"Users":{"u1":{"balance":99}}}'
  ]);
  assert.equal(result.used, true);
  assert.equal(result.value, true);
  assert.equal(fs.readFileSync(target, "utf8"), '{"Users":{"u1":{"balance":99}}}');
  assert.equal(fs.existsSync(temporary), false);
 } finally {
  fs.rmSync(directory, { recursive: true, force: true });
 }
});

test("record count preserves array-root compatibility", () => {
 assert.equal(countStoreRecords([{ u1: {} }]), 1);
});
test("Rust schema paths do not invoke record toJSON methods", t => {
 const diagnostics = require("../native").getStorageSchemaDiagnostics?.();
 if (!diagnostics?.active) {
  t.skip("Rust storage schema addon is not built or has been explicitly disabled");
  return;
 }
 let calls = 0;
 const users = {
  user: { balance: 10 },
  toJSON() { calls++; return null; }
 };
 const normalized = normalizeStoreData({ Users: users });
 assert.equal(normalized.Users, users);
 assert.equal(calls, 0);
 assert.equal(countStoreRecords({ Users: users }), 2);
 assert.equal(calls, 0);
});
test("invalid roots and collection shapes are rejected",()=>{
 assert.throws(()=>normalizeStoreData([]),/Cấu trúc database JSON không hợp lệ/);
 assert.throws(()=>normalizeStoreData({Threads:[]}),/Bảng Threads không phải object hợp lệ/);
 assert.throws(()=>normalizeStoreData({Users:"invalid"}),/Bảng Users không phải object hợp lệ/);
});
