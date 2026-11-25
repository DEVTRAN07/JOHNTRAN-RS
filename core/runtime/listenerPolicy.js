"use strict";

const nativeCore = require("../../native");

function requireRustListenerPolicy(operation, args = []) {
  const result = nativeCore.tryListenerPolicyOperation(operation, args);
  if (!result?.used || typeof result.value !== "boolean") {
    const status = nativeCore.getListenerPolicyDiagnostics?.() || {};
    throw new Error(
      "Rust listener policy is required (" + operation + "): " +
      (status.lastError || status.loadError || "native domain-core addon is unavailable")
    );
  }
  return result.value;
}

function shouldAllowPrivateCommand(isPrivateMessage, allowPrivateCommand) {
  return requireRustListenerPolicy(
    "listener_should_allow_private_command",
    [isPrivateMessage === true, allowPrivateCommand !== false]
  );
}

function shouldExecuteMessageCommand(skipCommandExecution) {
  return requireRustListenerPolicy(
    "listener_should_execute_message_command",
    [skipCommandExecution === true]
  );
}

function shouldProcessUndoEvent(isSelfMessage, allowSelfAnti) {
  return requireRustListenerPolicy(
    "listener_should_process_undo_event",
    [isSelfMessage === true, allowSelfAnti === true]
  );
}

function shouldCacheIncomingMessage(isSelfMessage, isGroupThread, allowSelfAnti) {
  return requireRustListenerPolicy(
    "listener_should_cache_incoming_message",
    [isSelfMessage === true, isGroupThread === true, allowSelfAnti === true]
  );
}

function shouldReplayOldMessage(rawTimestamp, reconnectSinceMs) {
  return requireRustListenerPolicy(
    "listener_should_replay_old_message",
    [Number(rawTimestamp), Number(reconnectSinceMs)]
  );
}

function canExecuteSelfCommand(isSelfMessage, allowSelfCommand) {
  return requireRustListenerPolicy(
    "listener_can_execute_self_command",
    [isSelfMessage === true, allowSelfCommand === true]
  );
}

function isNavigation(commandName, content, prefix) {
  if (!content) return false;
  return requireRustListenerPolicy(
    "listener_is_navigation",
    [String(commandName || ""), String(content), String(prefix || "")]
  );
}

function isCommandNav(commandName, content, prefix) {
  if (!content) return false;
  return requireRustListenerPolicy(
    "listener_is_command_navigation",
    [String(commandName || ""), String(content), String(prefix || "")]
  );
}

function computeReconnectDelay(
  attempt,
  baseMs,
  maxMs,
  jitterRatio,
  randomValue,
  defaultBaseMs,
  defaultMaxMs
) {
  const result = nativeCore.tryListenerPolicyOperation("listener_compute_reconnect_delay", [
    Number(attempt),
    Number(baseMs),
    Number(maxMs),
    Number(jitterRatio),
    Number(randomValue),
    Number(defaultBaseMs),
    Number(defaultMaxMs)
  ]);
  if (!result?.used || typeof result.value !== "number" || Number.isNaN(result.value)) {
    const status = nativeCore.getListenerPolicyDiagnostics?.() || {};
    throw new Error(
      "Rust listener reconnect policy is required: " +
      (status.lastError || status.loadError || "native domain-core addon is unavailable")
    );
  }
  return result.value;
}

module.exports = {
  shouldAllowPrivateCommand,
  shouldExecuteMessageCommand,
  shouldProcessUndoEvent,
  shouldCacheIncomingMessage,
  shouldReplayOldMessage,
  canExecuteSelfCommand,
  computeReconnectDelay,
  isNavigation,
  isCommandNav,
  getNativeDiagnostics: nativeCore.getListenerPolicyDiagnostics
};
