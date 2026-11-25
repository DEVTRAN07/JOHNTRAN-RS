"use strict";

const nativeCore = require("../../../native");

/**
 * Pure group policy adapter.
 *
 * JS only unwraps the already-cached DB snapshot and maps Rust results back
 * onto application records. All ON/OFF, command exception, menu flag and
 * snapshot decisions are made by the Rust domain core.
 */
function requireRust(operation, args = []) {
  const result = nativeCore.tryGroupStateOperation(operation, args);
  if (!result?.used) {
    const status = nativeCore.getGroupStateDiagnostics?.() || {};
    throw new Error(
      "Rust group-state policy is required (" + operation + "): " +
      (status.lastError || status.loadError || "native domain-core addon is unavailable")
    );
  }
  return result.value;
}

function readBotEnabled(threadOrData) {
  const data = threadOrData?.data && typeof threadOrData.data === "object"
    ? threadOrData.data
    : threadOrData;
  return Boolean(data && typeof data === "object" && data.bot_enabled === true);
}

function isEnabled(threadOrData) {
  const value = requireRust("group_is_enabled", [readBotEnabled(threadOrData)]);
  if (typeof value !== "boolean") throw new TypeError("Rust group_is_enabled must return a boolean");
  return value;
}

function isAllowedControl(commandName, args = []) {
  const value = requireRust("group_is_allowed_control", [
    String(commandName || ""),
    String(args?.[0] || "")
  ]);
  if (typeof value !== "boolean") throw new TypeError("Rust group control policy must return a boolean");
  return value;
}

function isAllowedControlMessage(content, prefix) {
  const value = requireRust("group_is_allowed_control_message", [
    typeof content === "string" ? content : "",
    typeof prefix === "string" ? prefix : ""
  ]);
  if (typeof value !== "boolean") {
    throw new TypeError("Rust group control-message policy must return a boolean");
  }
  return value;
}

/**
 * One Rust crossing owns both the cached enabled flag and the only allowed
 * command exception (/bot on|status) while the group is OFF.
 */
function resolveMessageAdmission(threadOrData, content, prefix) {
  const enabled = readBotEnabled(threadOrData);
  const value = requireRust("group_message_admission", [
    enabled,
    typeof content === "string" ? content : "",
    typeof prefix === "string" ? prefix : ""
  ]);
  if (!Array.isArray(value) || value.length !== 2 ||
      typeof value[0] !== "boolean" || typeof value[1] !== "boolean") {
    throw new TypeError("Rust group_message_admission returned an invalid result tuple");
  }
  return { botEnabled: value[0], allowControl: value[1] };
}

function canRunCommandInGroup(threadInfo, commandName, args = []) {
  const value = requireRust("group_can_run_command", [
    readBotEnabled(threadInfo),
    String(commandName || ""),
    String(args?.[0] || "")
  ]);
  if (typeof value !== "boolean") throw new TypeError("Rust group_can_run_command must return a boolean");
  return value;
}

function isCommandDisabled(threadInfo, commandName) {
  const data = threadInfo?.data && typeof threadInfo.data === "object"
    ? threadInfo.data
    : threadInfo;
  const configured = Array.isArray(data?.disabled_commands)
    ? data.disabled_commands.filter(value => typeof value === "string")
    : [];
  const value = requireRust("group_is_command_disabled", [
    configured,
    String(commandName || "")
  ]);
  if (typeof value !== "boolean") {
    throw new TypeError("Rust group_is_command_disabled must return a boolean");
  }
  return value;
}

function canRunSensitiveCommandInGroup(requiresRegisteredAdminGroup, registeredAdminGroups, threadId) {
  const registered = Array.isArray(registeredAdminGroups)
    ? registeredAdminGroups.filter(value => typeof value === "string")
    : [];
  const value = requireRust("group_sensitive_command_admission", [
    requiresRegisteredAdminGroup === true,
    registered,
    String(threadId)
  ]);
  if (typeof value !== "boolean") {
    throw new TypeError("Rust group_sensitive_command_admission must return a boolean");
  }
  return value;
}

function resolveModerationSkips({
  isGroupThread = false,
  threadData = null,
  threadInfo = null,
  antiCommand = null,
  skipAnti = false,
  skipGuard = false
} = {}) {
  const hasSnapshot = Boolean(threadData && typeof threadData === "object");
  const source = hasSnapshot ? (threadData?.data || threadData) : null;
  const getRelevantKeys = antiCommand?._test?.getRelevantAntiProtectionKeys;
  const antiRulesResolved = isGroupThread === true &&
    hasSnapshot &&
    skipAnti !== true &&
    typeof getRelevantKeys === "function";
  const activeAntiRules = antiRulesResolved
    ? getRelevantKeys("message").map(key => source?.[key] === true)
    : [];
  const eventGuardEnabled = hasSnapshot &&
    (threadInfo?.event_guard ?? source?.event_guard) === true;

  const result = requireRust("group_resolve_moderation_skips", [
    isGroupThread === true,
    hasSnapshot,
    skipAnti === true,
    skipGuard === true,
    antiRulesResolved,
    activeAntiRules,
    eventGuardEnabled
  ]);
  if (!Array.isArray(result) || result.length !== 2 ||
      typeof result[0] !== "boolean" || typeof result[1] !== "boolean") {
    throw new TypeError("Rust moderation skip policy returned an invalid result tuple");
  }
  return { skipAnti: result[0], skipGuard: result[1] };
}

function resolveGameMessageRoutes({
  hasThreadId = false,
  isGroupThread = false,
  isSelfMessage = false,
  allowSelfMessage = false,
  hasActiveNoituSession = false
} = {}) {
  const result = requireRust("group_game_message_routes", [
    hasThreadId === true,
    isGroupThread === true,
    isSelfMessage === true,
    allowSelfMessage === true,
    hasActiveNoituSession === true
  ]);
  if (!Array.isArray(result) || result.length !== 2 ||
      typeof result[0] !== "boolean" || typeof result[1] !== "boolean") {
    throw new TypeError("Rust group_game_message_routes returned an invalid result tuple");
  }
  return { noitu: result[0], tlmn: result[1] };
}

function attachGroupBotState(groups, threadRecords) {
  const groupList = Array.isArray(groups) ? groups : [];
  const records = Array.isArray(threadRecords) ? threadRecords : [];
  const enabledIds = records
    .filter(record => readBotEnabled(record))
    .map(record => String(record?.threadId || record?.id || ""))
    .filter(Boolean);
  const groupIds = groupList.map(group => String(group?.gid || ""));
  const flags = requireRust("group_enabled_flags", [enabledIds, groupIds]);
  if (!Array.isArray(flags) || flags.length !== groupList.length ||
      !flags.every(value => typeof value === "boolean")) {
    throw new TypeError("Rust group_enabled_flags returned an invalid flag array");
  }
  return groupList.map((group, index) => ({
    ...group,
    botEnabled: flags[index]
  }));
}

function getGroupBotStateSnapshot(threadRecords) {
  const records = Array.isArray(threadRecords) ? threadRecords : [];
  const gids = records.map(record => String(record?.threadId || record?.id || ""));
  const enabledFlags = records.map(readBotEnabled);
  const snapshot = requireRust("group_state_snapshot", [gids, enabledFlags]);
  if (!Array.isArray(snapshot)) {
    throw new TypeError("Rust group_state_snapshot returned a non-array value");
  }
  const normalized = snapshot.map(item => ({
    gid: String(item?.gid || ""),
    botEnabled: item?.botEnabled === true || item?.bot_enabled === true
  })).filter(item => item.gid);
  if (normalized.length !== gids.filter(Boolean).length) {
    throw new TypeError("Rust group_state_snapshot returned an incomplete snapshot");
  }
  return normalized;
}

module.exports = {
  isEnabled,
  isAllowedControl,
  isAllowedControlMessage,
  resolveMessageAdmission,
  canRunCommandInGroup,
  isCommandDisabled,
  canRunSensitiveCommandInGroup,
  resolveModerationSkips,
  resolveGameMessageRoutes,
  attachGroupBotState,
  getGroupBotStateSnapshot,
  getNativeDiagnostics: nativeCore.getGroupStateDiagnostics
};
