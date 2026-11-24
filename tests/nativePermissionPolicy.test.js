"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const permissions = require("../core/runtime/middleware/permissions");
const { TRIT } = require("../core/runtime/trit");

function runFixtures() {
  const roleCases = [
    { role: 2, isBotAdmin: false },
    { role: 2, isBotAdmin: true },
    { role: 1, isBotAdmin: false, isSupport: false },
    { role: 1, isBotAdmin: false, isSupport: true },
    { role: 1, isBotAdmin: true, isSupport: false },
    { role: 0 },
    { role: "2", isBotAdmin: false },
    { role: 2, isBotAdmin: "trusted" }
  ];

  const groupCases = [
    { isGroup: false, threadInfo: { admin_only: true, support_only: true, box_only: true } },
    { isGroup: true, threadInfo: { admin_only: true, support_only: true, box_only: true } },
    { isGroup: true, threadInfo: { support_only: true, box_only: true } },
    { isGroup: true, threadInfo: { box_only: true } },
    { isGroup: true, threadInfo: { admin_only: true }, isBotAdmin: true },
    { isGroup: true, threadInfo: { support_only: true }, isSupport: true },
    { isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.TRUE },
    { isGroup: true, threadInfo: { box_only: true }, isBotAdmin: true },
    { isGroup: true, threadInfo: {}, isBotAdmin: "raw-admin", isSupport: "raw-support" },
    { isGroup: true, threadInfo: { admin_only: false, support_only: false, box_only: false }, groupAdminState: "1" },
    { isGroup: undefined, threadInfo: { admin_only: false, support_only: false, box_only: true } }
  ];

  const adminCases = [
    [null, "u1"],
    [undefined, "u1"],
    [{ creatorId: "u1" }, "u1"],
    [{ creatorId: 123 }, "123"],
    [{ adminIds: ["u1", "u2"] }, "u2"],
    [{ adminIds: [123] }, "123"],
    [{ adminIds: [123] }, 123],
    [{ creatorId: "u1" }, ""],
    [{ creatorId: "u1" }, null],
    [{}, 0],
    [{}, false],
    [{ creatorId: " 123 " }, 123],
    [{ creatorId: "0x10" }, 16],
    [{ creatorId: false }, 0],
    [{ creatorId: 0 }, false],
    [{ adminIds: ["123"] }, 123],
    [{ adminIds: [true] }, 1]
  ];

  return {
    role: roleCases.map(input => permissions.checkCommandRole(input)),
    group: groupCases.map(input => permissions.evaluateGroupPermissions(input)),
    adminStates: adminCases.map(([info, uid]) => permissions.resolveGroupAdminState(info, uid))
  };
}

test("Rust permission-policy addon exports all pure authorization operations", t => {
  const diagnostics = permissions.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.active, true, diagnostics.lastError || diagnostics.loadError || "Permission-policy Rust functions are inactive");
  for (const name of [
    "permissionCheckCommandRole",
    "permissionEvaluateGroup",
    "permissionResolveGroupAdminState",
    "permissionEvaluateCommandGate",
    "permissionEvaluateUserCommandGate"
  ]) {
    assert.ok(diagnostics.exports.includes(name), "missing N-API export: " + name);
  }
});

test("Rust role and group policy preserve JavaScript decisions and tri-state admin semantics", t => {
  if (!permissions.getNativeDiagnostics().loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  const previous = process.env.JT_RUST_PERMISSION_POLICY;
  try {
    process.env.JT_RUST_PERMISSION_POLICY = "0";
    const fallback = runFixtures();
    delete process.env.JT_RUST_PERMISSION_POLICY;
    const rust = runFixtures();
    assert.deepEqual(rust, fallback);
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_PERMISSION_POLICY;
    else process.env.JT_RUST_PERMISSION_POLICY = previous;
  }
});

function runCommandGateFixtures() {
  const cases = [
    { role: 0, isGroup: true, threadInfo: {}, groupAdminState: TRIT.UNKNOWN },
    { role: 2, isGroup: true, threadInfo: { admin_only: true } },
    { role: 1, isGroup: true, threadInfo: { support_only: true } },
    { role: 1, isSupport: true, isGroup: true, threadInfo: { support_only: true } },
    { role: 2, isBotAdmin: true, isGroup: true, threadInfo: { admin_only: true } },
    { role: 0, isGroup: false, threadInfo: { admin_only: true, support_only: true, box_only: true } },
    { role: 0, isGroup: true, threadInfo: { admin_only: true } },
    { role: 0, isGroup: true, threadInfo: { support_only: true } },
    { role: 0, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.UNKNOWN },
    { role: 0, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.FALSE },
    { role: 0, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.TRUE },
    { role: 0, isBotAdmin: true, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.FALSE },
    { role: "2", isGroup: true, threadInfo: {} },
    { role: 0, isGroup: undefined, threadInfo: { box_only: true }, groupAdminState: TRIT.UNKNOWN }
  ];
  return cases.map(input => permissions.evaluateCommandGate(input));
}

test("Rust combined command gate exports and preserves the authorization policy", t => {
  const diagnostics = permissions.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.active, true, diagnostics.lastError || diagnostics.loadError || "Permission-policy Rust functions are inactive");
  assert.ok(diagnostics.exports.includes("permissionEvaluateCommandGate"));
});

test("Rust combined command gate matches JS fallback and keeps box-only lookup explicit", t => {
  if (!permissions.getNativeDiagnostics().loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  const previous = process.env.JT_RUST_PERMISSION_POLICY;
  try {
    process.env.JT_RUST_PERMISSION_POLICY = "0";
    const fallback = runCommandGateFixtures();
    delete process.env.JT_RUST_PERMISSION_POLICY;
    const rust = runCommandGateFixtures();
    assert.deepEqual(rust, fallback);
    assert.equal(rust[8].kind, "needs-group-admin-lookup");
    assert.equal(rust[9].kind, "group-denied");
    assert.equal(rust[10].kind, "allow");
    assert.equal(rust[1].kind, "role-denied");
    assert.equal(rust[13].kind, "allow",
      "an omitted isGroup argument keeps the legacy private-message default");
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_PERMISSION_POLICY;
    else process.env.JT_RUST_PERMISSION_POLICY = previous;
  }
});

test("Rust user command gate exports the single-crossing authorization operation", t => {
  const diagnostics = permissions.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.active, true, diagnostics.lastError || diagnostics.loadError || "Permission-policy Rust functions are inactive");
  assert.ok(diagnostics.exports.includes("permissionEvaluateUserCommandGate"));
});

test("Rust user command gate matches JS role fallback and returns reusable role flags", t => {
  if (!permissions.getNativeDiagnostics().loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  const previousConfig = global.config;
  const previousUsers = global.users;
  const previousNative = process.env.JT_RUST_PERMISSION_POLICY;
  const config = { admin_bot: [" owner ", 123], support_bot: ["configured-support"] };
  const users = { admin: ["runtime-admin"], support: ["runtime-support"] };
  const cases = [
    { uid: "owner", role: 2, isGroup: true, threadInfo: {} },
    { uid: "123", role: 2, isGroup: true, threadInfo: { admin_only: true } },
    { uid: "runtime-admin", role: 2, isGroup: true, threadInfo: {} },
    { uid: "runtime-support", role: 1, isGroup: true, threadInfo: { support_only: true } },
    { uid: "configured-support", role: 1, isGroup: true, threadInfo: {} },
    { uid: "helper", role: 1, isGroup: true, threadInfo: {} },
    { uid: "runtime-support", role: 0, isGroup: true, threadInfo: { box_only: true } },
    { uid: "runtime-admin", role: 0, isGroup: true, threadInfo: { box_only: true } },
    { uid: "ordinary", role: 0, isGroup: false, threadInfo: { admin_only: true, support_only: true, box_only: true } },
    { uid: "ordinary", role: 2, isGroup: true, threadInfo: {} }
  ];
  try {
    global.config = config;
    global.users = users;
    process.env.JT_RUST_PERMISSION_POLICY = "0";
    const fallback = cases.map(input => permissions.__test.evaluateCommandGateForUserFallback({
      ...input, config, users
    }));
    delete process.env.JT_RUST_PERMISSION_POLICY;
    const rust = cases.map(input => permissions.evaluateCommandGateForUser(input));
    assert.deepEqual(rust, fallback);
    assert.equal(rust[0].isBotAdmin, true);
    assert.equal(rust[4].isSupport, true);
    assert.equal(rust[6].kind, "needs-group-admin-lookup");
    assert.equal(rust[7].kind, "allow");
    assert.equal(rust[9].kind, "role-denied");
  } finally {
    if (previousConfig === undefined) delete global.config;
    else global.config = previousConfig;
    if (previousUsers === undefined) delete global.users;
    else global.users = previousUsers;
    if (previousNative === undefined) delete process.env.JT_RUST_PERMISSION_POLICY;
    else process.env.JT_RUST_PERMISSION_POLICY = previousNative;
  }
});

test("group permission middleware retains its synchronous fast path and asynchronous Zalo verification", async () => {
  const fast = permissions.checkGroupPermissions({
    isGroup: true,
    threadInfo: { admin_only: true },
    isBotAdmin: true
  });
  assert.equal(typeof fast?.then, "undefined");
  assert.equal(fast.denied, null);

  const live = permissions.checkGroupPermissions({
    isGroup: true,
    threadId: "permission-policy-test",
    UIDUsage: "owner",
    threadInfo: { box_only: true },
    api: {
      async getGroupInfo(threadId) {
        return { gridInfoMap: { [threadId]: { creatorId: "owner" } } };
      }
    },
    logger: { log() {} }
  });
  assert.equal(typeof live?.then, "function");
  assert.equal((await live).denied, null);
});
