"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const permissions = require("../core/runtime/middleware/permissions");
const { TRIT } = require("../core/runtime/trit");

test("Rust authorization addon is required and exports every command policy", t => {
  const diagnostics = permissions.getNativeDiagnostics();
  if (!diagnostics.loaded) {
    t.skip("native domain-core addon is not built in this environment");
    return;
  }
  assert.equal(diagnostics.active, true);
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

test("Rust owns command role decisions", t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  assert.ok(permissions.checkCommandRole({ role: 2, isBotAdmin: false }).denied);
  assert.equal(permissions.checkCommandRole({ role: 2, isBotAdmin: true }).denied, null);
  assert.ok(permissions.checkCommandRole({ role: 1, isBotAdmin: false, isSupport: false }).denied);
  assert.equal(permissions.checkCommandRole({ role: 1, isSupport: true }).denied, null);
  assert.equal(permissions.checkCommandRole({ role: 0 }).denied, null);
});

test("Rust owns group-only policy decisions and preserves their order", t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  const privateMessage = permissions.evaluateGroupPermissions({
    isGroup: false,
    threadInfo: { admin_only: true, support_only: true, box_only: true }
  });
  assert.equal(privateMessage.denied, null);

  const adminOnly = permissions.evaluateGroupPermissions({
    isGroup: true, threadInfo: { admin_only: true, support_only: true, box_only: true }
  });
  assert.match(adminOnly.denied, /admin bot/);

  const supportOnly = permissions.evaluateGroupPermissions({
    isGroup: true, threadInfo: { support_only: true, box_only: true }
  });
  assert.match(supportOnly.denied, /support bot/);

  const boxOnly = permissions.evaluateGroupPermissions({
    isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.FALSE
  });
  assert.match(boxOnly.denied, /trưởng nhóm/);

  assert.equal(permissions.evaluateGroupPermissions({
    isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.TRUE
  }).denied, null);
});

test("Rust resolves the group-admin tri-state without a JavaScript decision fallback", t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  const cases = [
    [null, "u1", -1],
    [undefined, "u1", -1],
    [{ creatorId: "u1" }, "u1", 1],
    [{ creatorId: 123 }, "123", 1],
    [{ adminIds: ["u1", "u2"] }, "u2", 1],
    [{ adminIds: [123] }, "123", 0],
    [{ adminIds: [123] }, 123, 1],
    [{ creatorId: "u1" }, "", 0],
    [{ creatorId: "u1" }, null, 0],
    [{}, 0, 0],
    [{}, false, 0],
    [{ creatorId: " 123 " }, 123, 1],
    [{ creatorId: "0x10" }, 16, 1],
    [{ creatorId: false }, 0, 1],
    [{ creatorId: 0 }, false, 1],
    [{ adminIds: ["123"] }, 123, 0],
    [{ adminIds: [true] }, 1, 0]
  ];
  for (const [group, uid, expected] of cases) {
    assert.equal(permissions.resolveGroupAdminState(group, uid), expected);
  }
});

test("Rust combined command gate keeps an unknown box-only state explicit", t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  assert.equal(permissions.evaluateCommandGate({
    role: 0, isGroup: true, threadInfo: {}
  }).kind, "allow");
  assert.equal(permissions.evaluateCommandGate({
    role: 2, isGroup: true, threadInfo: {}
  }).kind, "role-denied");
  assert.equal(permissions.evaluateCommandGate({
    role: 0, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.UNKNOWN
  }).kind, "needs-group-admin-lookup");
  assert.equal(permissions.evaluateCommandGate({
    role: 0, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.FALSE
  }).kind, "group-denied");
  assert.equal(permissions.evaluateCommandGate({
    role: 0, isGroup: true, threadInfo: { box_only: true }, groupAdminState: TRIT.TRUE
  }).kind, "allow");
});

test("Rust resolves identity, role and group authorization in one operation", t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  const previousConfig = global.config;
  const previousUsers = global.users;
  global.config = { admin_bot: [" owner ", 123], support_bot: ["configured-support"] };
  global.users = { admin: ["runtime-admin"], support: ["runtime-support"] };
  try {
    const owner = permissions.evaluateCommandGateForUser({
      uid: "owner", role: 2, isGroup: true, threadInfo: {}
    });
    assert.equal(owner.kind, "allow");
    assert.equal(owner.isBotAdmin, true);
    assert.equal(owner.isSupport, false);

    const configuredSupport = permissions.evaluateCommandGateForUser({
      uid: "configured-support", role: 1, isGroup: true, threadInfo: {}
    });
    assert.equal(configuredSupport.kind, "allow");
    assert.equal(configuredSupport.isSupport, true);

    const ordinary = permissions.evaluateCommandGateForUser({
      uid: "helper", role: 1, isGroup: true, threadInfo: {}
    });
    assert.equal(ordinary.kind, "role-denied");

    const unknownBoxAdmin = permissions.evaluateCommandGateForUser({
      uid: "runtime-support", role: 0, isGroup: true, threadInfo: { box_only: true }
    });
    assert.equal(unknownBoxAdmin.kind, "needs-group-admin-lookup");

    const botAdmin = permissions.evaluateCommandGateForUser({
      uid: "runtime-admin", role: 0, isGroup: true, threadInfo: { box_only: true }
    });
    assert.equal(botAdmin.kind, "allow");
  } finally {
    if (previousConfig === undefined) delete global.config;
    else global.config = previousConfig;
    if (previousUsers === undefined) delete global.users;
    else global.users = previousUsers;
  }
});

test("group permission middleware keeps its synchronous fast path", t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  let apiCalls = 0;
  const result = permissions.checkGroupPermissions({
    api: { getGroupInfo() { apiCalls++; throw new Error("must not be called"); } },
    threadId: "group-1",
    isGroup: true,
    UIDUsage: "user-1",
    threadInfo: {},
    logger: { log() {} }
  });
  assert.equal(typeof result?.then, "undefined");
  assert.equal(result.denied, null);
  assert.equal(apiCalls, 0);
});

test("box-only group permission uses Zalo lookup only for the unknown admin state", async t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  let apiCalls = 0;
  const result = permissions.checkGroupPermissions({
    api: {
      async getGroupInfo(threadId) {
        apiCalls++;
        return { gridInfoMap: { [threadId]: { creatorId: "user-1", adminIds: [] } } };
      }
    },
    threadId: "group-box-only",
    isGroup: true,
    UIDUsage: "user-1",
    threadInfo: { box_only: true },
    logger: { log() {} }
  });
  assert.equal(typeof result?.then, "function");
  assert.equal((await result).denied, null);
  assert.equal(apiCalls, 1);
});

test("box-only lookup failure remains fail-closed", async t => {
  if (!permissions.getNativeDiagnostics().active) {
    t.skip("Rust permission policy is unavailable");
    return;
  }
  const result = await permissions.checkGroupPermissions({
    api: { getGroupInfo: async () => { throw new Error("offline"); } },
    threadId: "group-lookup-failed",
    isGroup: true,
    UIDUsage: "member",
    threadInfo: { box_only: true },
    logger: { log() {} }
  });
  assert.match(result.denied, /trưởng nhóm/);
});
