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

module.exports = {
  shouldExecuteMessageCommand,
  shouldProcessUndoEvent,
  shouldCacheIncomingMessage,
  shouldReplayOldMessage,
  getNativeDiagnostics: nativeCore.getListenerPolicyDiagnostics
};
