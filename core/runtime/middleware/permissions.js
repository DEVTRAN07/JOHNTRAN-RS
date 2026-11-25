"use strict";

const nativeCore = require("../../../native");
const { TRIT } = require("../trit");
const { getGroupAdminState } = require("../groupAdmin");

const ROLE_DENIED_MESSAGE = "🚫 Bạn không có quyền sử dụng lệnh này.";
const GROUP_DENIED_MESSAGES = Object.freeze({
  1: "❌ Nhóm đã bật chế độ chỉ admin bot được dùng lệnh.",
  2: "❌ Nhóm đã bật chế độ chỉ support bot hoặc admin bot được dùng lệnh.",
  3: "❌ Nhóm đã bật chế độ chỉ trưởng nhóm hoặc phó nhóm được dùng lệnh."
});

const COMMAND_GATE_RESULTS = Object.freeze({
  0: Object.freeze({ kind: "allow", denied: null }),
  1: Object.freeze({ kind: "role-denied", denied: ROLE_DENIED_MESSAGE }),
  2: Object.freeze({ kind: "group-denied", denied: GROUP_DENIED_MESSAGES[1] }),
  3: Object.freeze({ kind: "group-denied", denied: GROUP_DENIED_MESSAGES[2] }),
  4: Object.freeze({ kind: "needs-group-admin-lookup", denied: null }),
  5: Object.freeze({ kind: "group-denied", denied: GROUP_DENIED_MESSAGES[3] })
});

function requireRustPermission(operation, args = []) {
  const result = nativeCore.tryPermissionPolicyOperation(operation, args);
  if (!result?.used) {
    const status = nativeCore.getPermissionPolicyDiagnostics?.() || {};
    throw new Error(
      "Rust permission policy is required (" + operation + "): " +
      (status.lastError || status.loadError || "native domain-core addon is unavailable")
    );
  }
  return result.value;
}

function normalizePermissionUidList(values) {
  return Array.isArray(values) ? values.map(value => String(value)) : [];
}

function normalizeAdminState(isGroup, state) {
  if (isGroup !== true) return state === TRIT.TRUE ? TRIT.TRUE : TRIT.FALSE;
  return Number.isInteger(state) && [-1, 0, 1].includes(state)
    ? state
    : TRIT.UNKNOWN;
}

function checkCommandRole({ role = 0, isBotAdmin = false, isSupport = false } = {}) {
  const denied = requireRust("permission_check_command_role", [
    role === 2,
    role === 1,
    Boolean(isBotAdmin),
    Boolean(isSupport)
  ]);
  if (typeof denied !== "boolean") {
    throw new TypeError("Rust permission role result must be a boolean");
  }
  return { denied: denied ? ROLE_DENIED_MESSAGE : null };
}

function evaluateGroupPermissions({
  isGroup,
  threadInfo,
  isBotAdmin = false,
  isSupport = false,
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const isPrivateMessage = isGroup === false;
  const isGroupAdmin = normalizeAdminState(isGroup, groupAdminState) === TRIT.TRUE;
  const decision = Number(requireRust("permission_evaluate_group", [
    isPrivateMessage,
    Boolean(threadInfo?.admin_only),
    Boolean(threadInfo?.support_only),
    Boolean(threadInfo?.box_only),
    Boolean(isBotAdmin),
    Boolean(isSupport),
    isGroupAdmin
  ]));
  if (decision === 0) {
    return {
      denied: null,
      isBotAdmin,
      isSupport,
      isGroupAdmin: isPrivateMessage ? false : isGroupAdmin
    };
  }
  if (GROUP_DENIED_MESSAGES[decision]) {
    return { denied: GROUP_DENIED_MESSAGES[decision] };
  }
  throw new TypeError("Rust permission group policy returned an unknown decision: " + decision);
}

function resolveGroupAdminState(groupInfo, UIDUsage) {
  const groupInfoPresent = Boolean(groupInfo);
  const hasUserId = UIDUsage !== undefined && UIDUsage !== null && UIDUsage !== "";
  const input = JSON.stringify({
    groupInfo: groupInfoPresent ? groupInfo : null,
    uid: UIDUsage === undefined ? null : UIDUsage,
    groupInfoPresent,
    hasUserId
  });
  const state = Number(requireRust("permission_resolve_group_admin_state", [input]));
  if (![-1, 0, 1].includes(state)) {
    throw new TypeError("Rust group-admin state returned an invalid tri-state value");
  }
  return state;
}

function evaluateCommandGate({
  role = 0,
  isBotAdmin = false,
  isSupport = false,
  isGroup = false,
  threadInfo = {},
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const state = normalizeAdminState(isGroup, groupAdminState);
  const decision = Number(requireRust("permission_evaluate_command_gate", [
    role === 2,
    role === 1,
    Boolean(isBotAdmin),
    Boolean(isSupport),
    isGroup === false,
    Boolean(threadInfo?.admin_only),
    Boolean(threadInfo?.support_only),
    Boolean(threadInfo?.box_only),
    state
  ]));
  const result = COMMAND_GATE_RESULTS[decision];
  if (!result) {
    throw new TypeError("Rust command gate returned an unknown decision: " + decision);
  }
  return result;
}

/**
 * Resolve identity role and authorization in one Rust/N-API crossing.
 * The only deferred JavaScript step is an external Zalo admin lookup when
 * Rust explicitly returns needs-group-admin-lookup for a box_only group.
 */
function evaluateCommandGateForUser({
  uid,
  role = 0,
  isGroup = false,
  threadInfo = {},
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const effectiveAdminState = normalizeAdminState(isGroup, groupAdminState);
  const config = global.config || {};
  const users = global.users || {};
  const result = requireRust("permission_evaluate_user_command_gate", [
    uid === undefined || uid === null ? "" : String(uid),
    normalizePermissionUidList(config?.admin_bot),
    normalizePermissionUidList(users?.admin),
    normalizePermissionUidList(users?.support),
    normalizePermissionUidList(config?.support_bot),
    role === 2,
    role === 1,
    isGroup === false,
    Boolean(threadInfo?.admin_only),
    Boolean(threadInfo?.support_only),
    Boolean(threadInfo?.box_only),
    effectiveAdminState
  ]);
  if (!Array.isArray(result) || result.length < 3 ||
      !Number.isInteger(result[0]) ||
      !Object.prototype.hasOwnProperty.call(COMMAND_GATE_RESULTS, result[0]) ||
      ![0, 1].includes(result[1]) ||
      ![0, 1].includes(result[2])) {
    throw new TypeError("Rust user command gate returned an invalid result tuple");
  }
  return {
    ...COMMAND_GATE_RESULTS[result[0]],
    isBotAdmin: result[1] === 1,
    isSupport: result[2] === 1
  };
}

function checkGroupPermissions({
  api,
  threadId,
  isGroup,
  UIDUsage,
  threadInfo,
  isBotAdmin = false,
  isSupport = false,
  isGroupAdmin = false,
  logger = console
} = {}) {
  if (!isGroup || !threadInfo?.box_only || isBotAdmin) {
    return evaluateGroupPermissions({ isGroup, threadInfo, isBotAdmin, isSupport });
  }

  if (isGroupAdmin === true) {
    return evaluateGroupPermissions({
      isGroup,
      threadInfo,
      isBotAdmin,
      isSupport,
      groupAdminState: TRIT.TRUE
    });
  }

  return getGroupAdminState(api, threadId, UIDUsage)
    .then(state => evaluateGroupPermissions({
      isGroup,
      threadInfo,
      isBotAdmin,
      isSupport,
      groupAdminState: state === true
        ? TRIT.TRUE
        : state === false ? TRIT.FALSE : TRIT.UNKNOWN
    }))
    .catch(error => {
      logger.log?.("Không thể lấy thông tin nhóm từ API: " + (error?.message || error), "warn");
      return evaluateGroupPermissions({
        isGroup,
        threadInfo,
        isBotAdmin,
        isSupport,
        groupAdminState: TRIT.UNKNOWN
      });
    });
}

module.exports = {
  checkCommandRole,
  evaluateCommandGate,
  evaluateCommandGateForUser,
  checkGroupPermissions,
  evaluateGroupPermissions,
  resolveGroupAdminState,
  getNativeDiagnostics: nativeCore.getPermissionPolicyDiagnostics
};
