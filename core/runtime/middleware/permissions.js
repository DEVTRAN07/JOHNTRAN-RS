"use strict";

const nativeCore = require("../../../native");

const { TRIT, fromBoolean, isTrue } = require("../trit");
const { getGroupAdminState } = require("../groupAdmin");

/**
 * Permission checks used by the command pipeline.
 * Group-admin verification is a genuine three-state decision:
 * unknown (-1), not admin (0), admin (1).
 * The common path returns synchronously. A Promise is created only when
 * box_only requires a live Zalo group-admin lookup.
 */
function checkCommandRoleFallback({ role = 0, isBotAdmin = false, isSupport = false } = {}) {
  if ((role === 2 && !isBotAdmin) || (role === 1 && !isBotAdmin && !isSupport)) {
    return { denied: "🚫 Bạn không có quyền sử dụng lệnh này." };
  }
  return { denied: null };
}

function evaluateGroupPermissionsFallback({
  isGroup,
  threadInfo,
  isBotAdmin = false,
  isSupport = false,
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  // Group-level restrictions must never leak into private conversations.
  if (isGroup === false) {
    return { denied: null, isBotAdmin, isSupport, isGroupAdmin: false };
  }
  if (threadInfo?.admin_only && !isBotAdmin) {
    return { denied: "❌ Nhóm đã bật chế độ chỉ admin bot được dùng lệnh." };
  }
  if (threadInfo?.support_only && !isSupport && !isBotAdmin) {
    return { denied: "❌ Nhóm đã bật chế độ chỉ support bot hoặc admin bot được dùng lệnh." };
  }
  if (threadInfo?.box_only && !isTrue(groupAdminState) && !isBotAdmin) {
    return { denied: "❌ Nhóm đã bật chế độ chỉ trưởng nhóm hoặc phó nhóm được dùng lệnh." };
  }
  return {
    denied: null,
    isBotAdmin,
    isSupport,
    isGroupAdmin: isTrue(groupAdminState)
  };
}

function resolveGroupAdminStateFallback(groupInfo, UIDUsage) {
  if (!groupInfo) return TRIT.UNKNOWN;
  const hasUserId = UIDUsage !== undefined && UIDUsage !== null && UIDUsage !== "";
  const isAdmin = hasUserId && (
    groupInfo.creatorId == UIDUsage ||
    (Array.isArray(groupInfo.adminIds) && groupInfo.adminIds.includes(UIDUsage))
  );
  return fromBoolean(isAdmin);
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
  // Most commands take this synchronous path: no API request and no Promise.
  if (!isGroup || !threadInfo?.box_only || isBotAdmin) {
    return evaluateGroupPermissions({ isGroup, threadInfo, isBotAdmin, isSupport });
  }

  // Zalo may include an explicit admin marker on the incoming group message.
  // Guard already trusts these positive markers. Reuse the same confirmed
  // signal here so box_only does not issue an extra getGroupInfo request for
  // every command sent by a known group admin. Never infer admin from a
  // missing/false marker; those users keep the live verification path.
  if (isGroupAdmin === true) {
    return evaluateGroupPermissions({
      isGroup,
      threadInfo,
      isBotAdmin,
      isSupport,
      groupAdminState: TRIT.TRUE
    });
  }

  const applyGroupAdminState = state => evaluateGroupPermissions({
    isGroup,
    threadInfo,
    isBotAdmin,
    isSupport,
    groupAdminState: state === true
      ? TRIT.TRUE
      : state === false ? TRIT.FALSE : TRIT.UNKNOWN
  });

  // The short-lived per-session cache also coalesces simultaneous command
  // checks that need the same group's creator/deputy list.
  return getGroupAdminState(api, threadId, UIDUsage)
    .then(applyGroupAdminState)
    .catch(error => {
      logger.log?.("Không thể lấy thông tin nhóm từ API: " + (error?.message || error), "warn");
      return applyGroupAdminState(null);
    });
}


const ROLE_DENIED_MESSAGE = "🚫 Bạn không có quyền sử dụng lệnh này.";
const GROUP_DENIED_MESSAGES = Object.freeze({
  1: "❌ Nhóm đã bật chế độ chỉ admin bot được dùng lệnh.",
  2: "❌ Nhóm đã bật chế độ chỉ support bot hoặc admin bot được dùng lệnh.",
  3: "❌ Nhóm đã bật chế độ chỉ trưởng nhóm hoặc phó nhóm được dùng lệnh."
});

function checkCommandRole({ role = 0, isBotAdmin = false, isSupport = false } = {}) {
  const result = nativeCore.tryPermissionPolicyOperation("permission_check_command_role", [
    role === 2,
    role === 1,
    Boolean(isBotAdmin),
    Boolean(isSupport)
  ]);
  if (result.used && typeof result.value === "boolean") {
    return { denied: result.value ? ROLE_DENIED_MESSAGE : null };
  }
  return checkCommandRoleFallback({ role, isBotAdmin, isSupport });
}

const COMMAND_GATE_RESULTS = Object.freeze({
  0: { kind: "allow", denied: null },
  1: { kind: "role-denied", denied: ROLE_DENIED_MESSAGE },
  2: { kind: "group-denied", denied: GROUP_DENIED_MESSAGES[1] },
  3: { kind: "group-denied", denied: GROUP_DENIED_MESSAGES[2] },
  4: { kind: "needs-group-admin-lookup", denied: null },
  5: { kind: "group-denied", denied: GROUP_DENIED_MESSAGES[3] }
});

function evaluateCommandGateFallback({
  role = 0,
  isBotAdmin = false,
  isSupport = false,
  isGroup = false,
  threadInfo = {},
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const roleCheck = checkCommandRoleFallback({ role, isBotAdmin, isSupport });
  if (roleCheck.denied) return COMMAND_GATE_RESULTS[1];

  if (isGroup === false) return COMMAND_GATE_RESULTS[0];
  if (threadInfo?.admin_only && !isBotAdmin) return COMMAND_GATE_RESULTS[2];
  if (threadInfo?.support_only && !isSupport && !isBotAdmin) return COMMAND_GATE_RESULTS[3];
  if (threadInfo?.box_only && !isBotAdmin) {
    // A non-group/unknown caller follows the legacy synchronous denial path;
    // only an explicit group event can request the live Zalo lookup.
    if (isGroup === true && groupAdminState === TRIT.UNKNOWN) return COMMAND_GATE_RESULTS[4];
    if (!isTrue(groupAdminState)) return COMMAND_GATE_RESULTS[5];
  }
  return COMMAND_GATE_RESULTS[0];
}

function normalizePermissionUidList(values) {
  return Array.isArray(values) ? values.map(value => String(value)) : [];
}

function evaluateCommandGateForUserFallback({
  uid,
  role = 0,
  isGroup = false,
  threadInfo = {},
  groupAdminState = TRIT.UNKNOWN,
  config = global.config || {},
  users = global.users || {}
} = {}) {
  const target = uid === undefined || uid === null ? "" : String(uid).trim();
  const includes = values => Boolean(target && Array.isArray(values) &&
    values.some(value => String(value).trim() === target));
  const isBotAdmin = includes(config?.admin_bot) || includes(users?.admin);
  const isSupport = includes(users?.support) || includes(config?.support_bot);
  const gate = evaluateCommandGateFallback({
    role, isBotAdmin, isSupport, isGroup, threadInfo, groupAdminState
  });
  return { ...gate, isBotAdmin, isSupport };
}

/**
 * Resolve identity role and authorization policy in one Rust/N-API crossing.
 * The JavaScript fallback preserves the same config/runtime lists and trim rules.
 */
function evaluateCommandGateForUser({
  uid,
  role = 0,
  isGroup = false,
  threadInfo = {},
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const effectiveAdminState = isGroup === true
    ? (Number.isInteger(groupAdminState) && [-1, 0, 1].includes(groupAdminState) ? groupAdminState : TRIT.UNKNOWN)
    : (groupAdminState === TRIT.TRUE ? TRIT.TRUE : TRIT.FALSE);
  const config = global.config || {};
  const users = global.users || {};
  const args = [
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
  ];
  const result = nativeCore.tryPermissionPolicyOperation("permission_evaluate_user_command_gate", args);
  if (result.used && Array.isArray(result.value) && result.value.length >= 3 &&
      Number.isInteger(result.value[0]) &&
      Object.prototype.hasOwnProperty.call(COMMAND_GATE_RESULTS, result.value[0]) &&
      (result.value[1] === 0 || result.value[1] === 1) &&
      (result.value[2] === 0 || result.value[2] === 1)) {
    return {
      ...COMMAND_GATE_RESULTS[result.value[0]],
      isBotAdmin: result.value[1] === 1,
      isSupport: result.value[2] === 1
    };
  }
  return evaluateCommandGateForUserFallback({
    uid, role, isGroup, threadInfo, groupAdminState: effectiveAdminState,
    config, users
  });
}

function evaluateCommandGate({
  role = 0,
  isBotAdmin = false,
  isSupport = false,
  isGroup = false,
  threadInfo = {},
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const effectiveAdminState = isGroup === true
    ? (Number.isInteger(groupAdminState) && [-1, 0, 1].includes(groupAdminState) ? groupAdminState : TRIT.UNKNOWN)
    : (groupAdminState === TRIT.TRUE ? TRIT.TRUE : TRIT.FALSE);
  const payload = [
    role === 2,
    role === 1,
    Boolean(isBotAdmin),
    Boolean(isSupport),
    isGroup === false,
    Boolean(threadInfo?.admin_only),
    Boolean(threadInfo?.support_only),
    Boolean(threadInfo?.box_only),
    effectiveAdminState
  ];
  const result = nativeCore.tryPermissionPolicyOperation(
    "permission_evaluate_command_gate",
    payload
  );
  if (result.used && Number.isInteger(result.value) &&
      Object.prototype.hasOwnProperty.call(COMMAND_GATE_RESULTS, result.value)) {
    return COMMAND_GATE_RESULTS[result.value];
  }
  return evaluateCommandGateFallback({
    role, isBotAdmin, isSupport, isGroup, threadInfo,
    groupAdminState: effectiveAdminState
  });
}

function evaluateGroupPermissions({
  isGroup,
  threadInfo,
  isBotAdmin = false,
  isSupport = false,
  groupAdminState = TRIT.UNKNOWN
} = {}) {
  const isPrivateMessage = isGroup === false;
  const isAdminOnly = Boolean(threadInfo?.admin_only);
  const isSupportOnly = Boolean(threadInfo?.support_only);
  const isBoxOnly = Boolean(threadInfo?.box_only);
  const isBotAdminFlag = Boolean(isBotAdmin);
  const isSupportFlag = Boolean(isSupport);
  const isGroupAdminFlag = groupAdminState === TRIT.TRUE;
  const result = nativeCore.tryPermissionPolicyOperation("permission_evaluate_group", [
    isPrivateMessage,
    isAdminOnly,
    isSupportOnly,
    isBoxOnly,
    isBotAdminFlag,
    isSupportFlag,
    isGroupAdminFlag
  ]);
  if (result.used && Number.isInteger(result.value)) {
    if (result.value === 0) {
      return {
        denied: null,
        isBotAdmin,
        isSupport,
        isGroupAdmin: isPrivateMessage ? false : isGroupAdminFlag
      };
    }
    if (GROUP_DENIED_MESSAGES[result.value]) {
      return { denied: GROUP_DENIED_MESSAGES[result.value] };
    }
  }
  return evaluateGroupPermissionsFallback({
    isGroup, threadInfo, isBotAdmin, isSupport, groupAdminState
  });
}

function resolveGroupAdminState(groupInfo, UIDUsage) {
  const groupInfoPresent = Boolean(groupInfo);
  const hasUserId = UIDUsage !== undefined && UIDUsage !== null && UIDUsage !== "";
  const fallbackState = resolveGroupAdminStateFallback(groupInfo, UIDUsage);

  let payload;
  try {
    payload = JSON.stringify({
      groupInfo: groupInfoPresent ? groupInfo : null,
      uid: UIDUsage === undefined ? null : UIDUsage,
      groupInfoPresent,
      hasUserId
    });
  } catch {
    return fallbackState;
  }

  const result = nativeCore.tryPermissionPolicyOperation(
    "permission_resolve_group_admin_state",
    [payload]
  );
  return result.used && [-1, 0, 1].includes(result.value)
    ? result.value
    : fallbackState;
}

module.exports = {
  checkCommandRole,
  evaluateCommandGate,
  evaluateCommandGateForUser,
  checkGroupPermissions,
  evaluateGroupPermissions,
  resolveGroupAdminState,
  getNativeDiagnostics: nativeCore.getPermissionPolicyDiagnostics,
  __test: { checkCommandRoleFallback, evaluateGroupPermissionsFallback, resolveGroupAdminStateFallback, evaluateCommandGateFallback, evaluateCommandGateForUserFallback }
};
