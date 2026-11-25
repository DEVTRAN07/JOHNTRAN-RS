"use strict";
const path = require("path");
const fs = require("fs");

const NATIVE_DIR = path.resolve(__dirname);

function tryLoad(crateDir, addon) {
  const p = path.join(NATIVE_DIR, crateDir, addon);
  try {
    if (!fs.existsSync(p)) return { ok: false, err: new Error("missing: " + p) };
    const mod = require(p);
    return { ok: true, mod };
  } catch (err) {
    return { ok: false, err };
  }
}

const stickerNative = tryLoad("sticker-rs", "sticker_rs.node");
const canvasNative = tryLoad("canvas-rs", "canvas_rs.node");
const ffmpegNative = tryLoad("ffmpeg-rs", "ffmpeg_rs.node");
const textStyleNative = tryLoad("text-style-rs", "text_style_rs.node");
const commandParserNative = tryLoad("command-core-rs", "command_core_rs.node");
const gameCoreNative = tryLoad("game-core-rs", "game_core_rs.node");
const domainCoreNative = tryLoad("domain-core-rs", "domain_core_rs.node");
const zaloWireNative = tryLoad("zalo-wire-rs", "zalo_wire_rs.node");
let noituEngineLastError = null;
let noituSessionLastError = null;
let noituAiLastError = null;
let noituRoomLastError = null;
let noituRoomManager = null;
let noituServiceLastError = null;
let noituServiceManager = null;
let noituQuickServiceLastError = null;
let noituQuickServiceManager = null;
let caroServiceLastError = null;
let caroServiceManager = null;
let samServiceLastError = null;
let samServiceManager = null;
let tlmnServiceLastError = null;
let tlmnServiceManager = null;
let ghepchuServiceLastError = null;
let ghepchuServiceManager = null;
const GhepchuServiceManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeGhepchuServiceManager
  : null;
if (typeof GhepchuServiceManagerClass === "function") {
  try { ghepchuServiceManager = new GhepchuServiceManagerClass(); }
  catch (error) { ghepchuServiceLastError = String(error?.stack || error?.message || error); }
}
const NoituRoomManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeNoituRoomManager
  : null;
if (typeof NoituRoomManagerClass === "function") {
  try { noituRoomManager = new NoituRoomManagerClass(); }
  catch (error) { noituRoomLastError = String(error?.stack || error?.message || error); }
}
const NoituServiceManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeNoituServiceManager
  : null;
if (typeof NoituServiceManagerClass === "function") {
  try { noituServiceManager = new NoituServiceManagerClass(); }
  catch (error) { noituServiceLastError = String(error?.stack || error?.message || error); }
}
const NoituQuickServiceManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeNoituQuickServiceManager
  : null;
if (typeof NoituQuickServiceManagerClass === "function") {
  try { noituQuickServiceManager = new NoituQuickServiceManagerClass(); }
  catch (error) { noituQuickServiceLastError = String(error?.stack || error?.message || error); }
}
const CaroServiceManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeCaroServiceManager
  : null;
if (typeof CaroServiceManagerClass === "function") {
  try { caroServiceManager = new CaroServiceManagerClass(); }
  catch (error) { caroServiceLastError = String(error?.stack || error?.message || error); }
}
const SamServiceManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeSamServiceManager
  : null;
if (typeof SamServiceManagerClass === "function") {
  try { samServiceManager = new SamServiceManagerClass(); }
  catch (error) { samServiceLastError = String(error?.stack || error?.message || error); }
}
const TlmnServiceManagerClass = gameCoreNative.ok
  ? gameCoreNative.mod.NativeTlmnServiceManager
  : null;
if (typeof TlmnServiceManagerClass === "function") {
  try { tlmnServiceManager = new TlmnServiceManagerClass(); }
  catch (error) { tlmnServiceLastError = String(error?.stack || error?.message || error); }
}
let tlmnEngineLastError = null;

let groupStateLastError = null;let commandRegistryLastError = null;

function tryCommandRegistryOperation(operation, args = []) {
  if (!domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    commandRegistryLastError = "Rust command-registry export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    commandRegistryLastError = null;
    return { used: true, value };
  } catch (error) {
    commandRegistryLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getCommandRegistryDiagnostics() {
  const builder = domainCoreNative.ok
    ? domainCoreNative.mod.command_registry_build_index || domainCoreNative.mod.commandRegistryBuildIndex
    : null;
  const enabled = true;
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof builder === "function",
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: commandRegistryLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

let eventRegistryLastError = null;

function tryEventRegistryOperation(operation, args = []) {
  if (!domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    eventRegistryLastError = "Rust event-registry export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    eventRegistryLastError = null;
    return { used: true, value };
  } catch (error) {
    eventRegistryLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getEventRegistryDiagnostics() {
  const builder = domainCoreNative.ok
    ? domainCoreNative.mod.event_registry_build_index || domainCoreNative.mod.eventRegistryBuildIndex
    : null;
  const classifier = domainCoreNative.ok
    ? domainCoreNative.mod.event_registry_classify_event || domainCoreNative.mod.eventRegistryClassifyEvent
    : null;
  const manager = domainCoreNative.ok
    ? domainCoreNative.mod.NativeEventRegistryManager
    : null;
  const enabled = true;
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof builder === "function" && typeof classifier === "function",
    persistentManagerLoaded: typeof manager === "function",
    persistentManagerActive: enabled && typeof manager === "function",
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: eventRegistryLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}




let avatarParserLastError = null;

function tryAvatarOperation(operation, args = []) {
  if (process.env.JT_RUST_AVATAR_URLS !== "1" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    avatarParserLastError = "Rust avatar parser export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    avatarParserLastError = null;
    return { used: true, value };
  } catch (error) {
    avatarParserLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getAvatarParserDiagnostics() {
  const operation = domainCoreNative.ok
    ? domainCoreNative.mod.avatar_pick_by_uid || domainCoreNative.mod.avatarPickByUid
    : null;
  const enabled = process.env.JT_RUST_AVATAR_URLS === "1";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof operation === "function",
    lastError: avatarParserLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}


let recoveryPolicyLastError = null;

function tryRecoveryResourceAlerts(input) {
  if (!domainCoreNative.ok) return { used: false, value: null };
  const policy = domainCoreNative.mod.recovery_resource_alerts ||
    domainCoreNative.mod.recoveryResourceAlerts;
  if (typeof policy !== "function") {
    recoveryPolicyLastError = "Rust recovery resource-policy export is missing";
    return { used: false, value: null };
  }
  try {
    const value = policy(String(input ?? ""));
    recoveryPolicyLastError = null;
    return { used: true, value };
  } catch (error) {
    recoveryPolicyLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getRecoveryPolicyDiagnostics() {
  const policy = domainCoreNative.ok
    ? domainCoreNative.mod.recovery_resource_alerts ||
      domainCoreNative.mod.recoveryResourceAlerts
    : null;
  return {
    loaded: domainCoreNative.ok,
    enabled: process.env.JT_RUST_RECOVERY_POLICY === "1",
    active: process.env.JT_RUST_RECOVERY_POLICY === "1" && typeof policy === "function",
    lastError: recoveryPolicyLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

let errorJournalLastError = null;

function tryErrorJournalRedact(input) {
  if (!domainCoreNative.ok) return { used: false, value: null };
  const redact = domainCoreNative.mod.error_journal_redact ||
    domainCoreNative.mod.errorJournalRedact;
  if (typeof redact !== "function") {
    errorJournalLastError = "Rust error-journal redactor export is missing";
    return { used: false, value: null };
  }
  try {
    const value = redact(String(input ?? ""));
    errorJournalLastError = null;
    return { used: true, value };
  } catch (error) {
    errorJournalLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getErrorJournalDiagnostics() {
  const redact = domainCoreNative.ok
    ? domainCoreNative.mod.error_journal_redact ||
      domainCoreNative.mod.errorJournalRedact
    : null;
  return {
    loaded: domainCoreNative.ok,
    enabled: process.env.JT_RUST_ERROR_JOURNAL === "1",
    active: process.env.JT_RUST_ERROR_JOURNAL === "1" && typeof redact === "function",
    lastError: errorJournalLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}


let menuGroupLastError = null;

function tryMenuGroupOperation(operation, args = []) {
  if (process.env.JT_RUST_MENU_GROUPS === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    menuGroupLastError = "Rust menu-group export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    menuGroupLastError = null;
    return { used: true, value };
  } catch (error) {
    menuGroupLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getMenuGroupDiagnostics() {
  const operation = domainCoreNative.ok
    ? domainCoreNative.mod.menu_group_build_index || domainCoreNative.mod.menuGroupBuildIndex
    : null;
  const enabled = process.env.JT_RUST_MENU_GROUPS !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof operation === "function",
    lastError: menuGroupLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}



let storageSchemaLastError = null;
let configCoreLastError = null;

let listenerPolicyLastError = null;

function tryListenerPolicyOperation(operation, args = []) {
  if (!domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    listenerPolicyLastError = "Rust listener-policy export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    listenerPolicyLastError = null;
    return { used: true, value };
  } catch (error) {
    listenerPolicyLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getListenerPolicyDiagnostics() {
  const required = [
    "listener_should_allow_private_command",
    "listener_should_execute_message_command",
    "listener_should_process_undo_event",
    "listener_should_cache_incoming_message",
    "listener_should_replay_old_message",
    "listener_can_execute_self_command",
    "listener_compute_reconnect_delay",
    "listener_is_navigation",
    "listener_is_command_navigation"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  return {
    loaded: domainCoreNative.ok,
    enabled: true,
    active: domainCoreNative.ok && complete,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: listenerPolicyLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function tryGroupStateOperation(operation, args = []) {
  if (!domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    groupStateLastError = "Rust group-state export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    groupStateLastError = null;
    return { used: true, value };
  } catch (error) {
    groupStateLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

let requesterGreetingLastError = null;

function tryRequesterOperation(operation, args = []) {
  if (process.env.JT_RUST_REQUESTER_GREETING === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    requesterGreetingLastError = "Rust requester-greeting export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    requesterGreetingLastError = null;
    return { used: true, value };
  } catch (error) {
    requesterGreetingLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

let antiProtectionLastError = null;

function tryAntiProtectionOperation(operation, args = []) {
  if (process.env.JT_RUST_ANTI_PROTECTION === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    antiProtectionLastError = "Rust Anti-protection export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    antiProtectionLastError = null;
    return { used: true, value };
  } catch (error) {
    antiProtectionLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

let permissionPolicyLastError = null;

function tryPermissionPolicyOperation(operation, args = []) {
  if (!domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    permissionPolicyLastError = "Rust permission-policy export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    permissionPolicyLastError = null;
    return { used: true, value };
  } catch (error) {
    permissionPolicyLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

let restartPolicyLastError = null;

let soundCloudParserLastError = null;

function trySoundCloudExtractClientId(sources = []) {
  if (process.env.JT_RUST_SOUNDCLOUD_PARSER === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const parser = domainCoreNative.mod.soundcloud_extract_client_id ||
    domainCoreNative.mod.soundcloudExtractClientId;
  if (typeof parser !== "function") {
    soundCloudParserLastError = "Rust SoundCloud client_id parser export is missing";
    return { used: false, value: null };
  }
  try {
    const value = parser(Array.isArray(sources) ? sources : []);
    soundCloudParserLastError = null;
    return { used: true, value: value || null };
  } catch (error) {
    soundCloudParserLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function trySoundCloudExtractScriptAttributes(html) {
  if (process.env.JT_RUST_SOUNDCLOUD_PARSER === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const parser = domainCoreNative.mod.soundcloud_extract_script_attributes ||
    domainCoreNative.mod.soundcloudExtractScriptAttributes;
  if (typeof parser !== "function") {
    soundCloudParserLastError = "Rust SoundCloud script-attribute export is missing";
    return { used: false, value: null };
  }
  try {
    const value = parser(String(html || ""));
    soundCloudParserLastError = null;
    return { used: true, value: Array.isArray(value) ? value : [] };
  } catch (error) {
    soundCloudParserLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getSoundCloudParserDiagnostics() {
  const parser = domainCoreNative.ok
    ? domainCoreNative.mod.soundcloud_extract_client_id ||
      domainCoreNative.mod.soundcloudExtractClientId
    : null;
  const enabled = process.env.JT_RUST_SOUNDCLOUD_PARSER !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof parser === "function",
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: soundCloudParserLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function tryRestartPlan(args = []) {
  if (process.env.JT_RUST_RESTART_POLICY === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const planner = domainCoreNative.mod.restart_plan || domainCoreNative.mod.restartPlan;
  if (typeof planner !== "function") {
    restartPolicyLastError = "Rust restart policy export is missing";
    return { used: false, value: null };
  }
  try {
    const value = planner(...args);
    restartPolicyLastError = null;
    return { used: true, value };
  } catch (error) {
    restartPolicyLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

let httpRequestPolicyLastError = null;

function tryRequestBoundedInteger(args = []) {
  if (process.env.JT_RUST_HTTP_REQUEST_POLICY === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const fn = domainCoreNative.mod.request_bounded_integer ||
    domainCoreNative.mod.requestBoundedInteger;
  if (typeof fn !== "function") {
    httpRequestPolicyLastError = "Rust request_bounded_integer export is missing";
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    httpRequestPolicyLastError = null;
    return { used: true, value };
  } catch (error) {
    httpRequestPolicyLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function tryResolveHttpRequestPolicy(args = []) {
  if (process.env.JT_RUST_HTTP_REQUEST_POLICY === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const fn = domainCoreNative.mod.resolve_http_request_policy ||
    domainCoreNative.mod.resolveHttpRequestPolicy;
  if (typeof fn !== "function") {
    httpRequestPolicyLastError = "Rust resolve_http_request_policy export is missing";
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    httpRequestPolicyLastError = null;
    return { used: true, value };
  } catch (error) {
    httpRequestPolicyLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getCooldownManagerDiagnostics() {
  const managerClass = domainCoreNative.ok
    ? domainCoreNative.mod.NativeCooldownManager
    : null;
  const enabled = true;
  return {
    loaded: domainCoreNative.ok && typeof managerClass === "function",
    enabled,
    active: enabled && typeof managerClass === "function",
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getRateLimiterDiagnostics() {
  const limiterClass = domainCoreNative.ok
    ? domainCoreNative.mod.NativeSlidingWindowLimiter
    : null;
  const enabled = true;
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof limiterClass === "function",
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getHttpRequestPolicyDiagnostics() {
  const bounded = domainCoreNative.ok
    ? domainCoreNative.mod.request_bounded_integer || domainCoreNative.mod.requestBoundedInteger
    : null;
  const resolver = domainCoreNative.ok
    ? domainCoreNative.mod.resolve_http_request_policy || domainCoreNative.mod.resolveHttpRequestPolicy
    : null;
  const enabled = process.env.JT_RUST_HTTP_REQUEST_POLICY !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof bounded === "function" && typeof resolver === "function",
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: httpRequestPolicyLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getRestartPolicyDiagnostics() {
  const planner = domainCoreNative.ok
    ? domainCoreNative.mod.restart_plan || domainCoreNative.mod.restartPlan
    : null;
  const enabled = process.env.JT_RUST_RESTART_POLICY !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && typeof planner === "function",
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: restartPolicyLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getPermissionPolicyDiagnostics() {
  const required = [
    "permission_check_command_role",
    "permission_evaluate_group",
    "permission_resolve_group_admin_state",
    "permission_evaluate_command_gate",
    "permission_evaluate_user_command_gate"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  const enabled = true;
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && domainCoreNative.ok && complete,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: permissionPolicyLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getAntiProtectionDiagnostics() {
  const required = [
    "anti_is_supported_feature",
    "anti_protection_keys",
    "anti_protection_state",
    "anti_set_protection_state"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  const enabled = process.env.JT_RUST_ANTI_PROTECTION !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && domainCoreNative.ok && complete,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: antiProtectionLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getRequesterGreetingDiagnostics() {
  const required = [
    "requester_normalize_uid",
    "requester_includes_uid",
    "requester_get_admin_ids",
    "requester_get_bot_owner_id",
    "requester_is_bot_admin",
    "requester_is_support_user",
    "requester_is_bot_owner",
    "requester_role"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  const enabled = process.env.JT_RUST_REQUESTER_GREETING !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && domainCoreNative.ok && complete,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: requesterGreetingLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function getGroupStateDiagnostics() {
  const required = [
    "group_is_enabled",
    "group_is_allowed_control",
    "group_is_allowed_control_message",
    "group_message_admission",
    "group_can_run_command",
    "group_is_command_disabled",
    "group_sensitive_command_admission",
    "group_game_message_routes",
    "group_enabled_flags",
    "group_state_snapshot",
    "group_resolve_moderation_skips",
    "group_classify_bot_role"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  const enabled = true;
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && domainCoreNative.ok && complete,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: groupStateLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}


function tryConfigCoreOperation(operation, args = []) {
  if (process.env.JT_RUST_CONFIG_CORE === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    configCoreLastError = "Rust config-core export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    configCoreLastError = null;
    return { used: true, value };
  } catch (error) {
    configCoreLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getConfigCoreDiagnostics() {
  const required = ["config_validate_json", "config_redact_json", "config_resolve_database_config"];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  const enabled = process.env.JT_RUST_CONFIG_CORE !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && domainCoreNative.ok && complete,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: configCoreLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function tryStorageSchemaOperation(operation, args = []) {
  if (process.env.JT_RUST_STORAGE_SCHEMA === "0" || !domainCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = domainCoreNative.mod[operation] || domainCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    storageSchemaLastError = "Rust storage-schema export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    storageSchemaLastError = null;
    return { used: true, value };
  } catch (error) {
    storageSchemaLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getStorageSchemaDiagnostics() {
  const required = [
    "storage_normalize_store_data",
    "storage_count_store_records",
    "storage_write_atomic",
    "storage_serialize_store_pretty"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof domainCoreNative.mod?.[operation] === "function" ||
      typeof domainCoreNative.mod?.[camelName] === "function";
  });
  const writerClassAvailable = typeof domainCoreNative.mod?.NativeJsonStoreWriter === "function";
  const enabled = process.env.JT_RUST_STORAGE_SCHEMA !== "0";
  return {
    loaded: domainCoreNative.ok,
    enabled,
    active: enabled && domainCoreNative.ok && complete && writerClassAvailable,
    writerClassAvailable,
    exports: domainCoreNative.ok ? Object.keys(domainCoreNative.mod || {}) : [],
    lastError: storageSchemaLastError,
    loadError: domainCoreNative.ok ? null : String(domainCoreNative.err?.message || domainCoreNative.err)
  };
}

function tryTlmnOperation(operation, args = []) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = gameCoreNative.mod[operation] || gameCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    tlmnEngineLastError = "Rust Tiến Lên export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    tlmnEngineLastError = null;
    return { used: true, value };
  } catch (error) {
    tlmnEngineLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function tryTlmnServiceOperation(operation, payload = {}) {
  if (!tlmnServiceManager) {
    return { used: false, value: null };
  }
  try {
    const value = tlmnServiceManager.execute(String(operation || ""), payload || {});
    tlmnServiceLastError = null;
    return { used: true, value };
  } catch (error) {
    tlmnServiceLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getTlmnServiceDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(tlmnServiceManager) &&
      typeof tlmnServiceManager.execute === "function",
    lastError: tlmnServiceLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function tryGhepchuServiceOperation(operation, payload = {}) {
  if (!ghepchuServiceManager) {
    return { used: false, value: null };
  }
  try {
    const value = ghepchuServiceManager.execute(String(operation || ""), payload || {});
    ghepchuServiceLastError = null;
    return { used: true, value };
  } catch (error) {
    ghepchuServiceLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getGhepchuServiceDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(ghepchuServiceManager) &&
      typeof ghepchuServiceManager.execute === "function",
    lastError: ghepchuServiceLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function getTlmnEngineDiagnostics() {
  const required = [
    "tlmn_create_deck", "tlmn_shuffle_deck", "tlmn_deal_cards", "tlmn_normalize_text", "tlmn_card_code",
    "tlmn_parse_card_code", "tlmn_compare_cards", "tlmn_sort_hand",
    "tlmn_parse_rank", "tlmn_parse_rank_sequence", "tlmn_parse_play_text", "tlmn_analyze_combo",
    "tlmn_can_beat", "tlmn_validate_play", "tlmn_remove_cards",
    "tlmn_detect_white_hand", "tlmn_white_hand_high_card",
    "tlmn_white_hand_compare_cards", "tlmn_compare_white_hands",
    "tlmn_rank_label", "tlmn_card_label", "tlmn_format_cards"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof gameCoreNative.mod?.[operation] === "function" ||
      typeof gameCoreNative.mod?.[camelName] === "function";
  });
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && gameCoreNative.ok && complete,
    lastError: tlmnEngineLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

let samEngineLastError = null;

function trySamOperation(operation, args = []) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
  const fn = gameCoreNative.mod[operation] || gameCoreNative.mod[camelName];
  if (typeof fn !== "function") {
    samEngineLastError = "Rust Sâm export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    samEngineLastError = null;
    return { used: true, value };
  } catch (error) {
    samEngineLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getSamEngineDiagnostics() {
  const required = [
    "sam_create_deck",
    "sam_sort_hand",
    "sam_parse_play_text",
    "sam_shuffle_deck",
    "sam_deal_cards",
    "sam_normalize_text",
    "sam_parse_card_code",
    "sam_analyze_combo",
    "sam_can_beat",
    "sam_validate_play",
    "sam_remove_cards",
    "sam_detect_white_hand",
    "sam_compare_white_hands",
    "sam_card_label",
    "sam_format_cards"
  ];
  const complete = required.every(operation => {
    const camelName = operation.replace(/_([a-z])/g, (_, letter) => letter.toUpperCase());
    return typeof gameCoreNative.mod?.[operation] === "function" ||
      typeof gameCoreNative.mod?.[camelName] === "function";
  });
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && gameCoreNative.ok && complete,
    lastError: samEngineLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}


function trySamServiceOperation(operation, payload = {}) {
  if (!samServiceManager) {
    return { used: false, value: null };
  }
  try {
    const value = samServiceManager.execute(String(operation || ""), payload || {});
    samServiceLastError = null;
    return { used: true, value };
  } catch (error) {
    samServiceLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getSamServiceDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(samServiceManager) &&
      typeof samServiceManager.execute === "function",
    lastError: samServiceLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function trySamCalculateSettlement(room, now = Date.now()) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const fn = gameCoreNative.mod.sam_calculate_settlement || gameCoreNative.mod.samCalculateSettlement;
  if (typeof fn !== "function") {
    samEngineLastError = "Rust Sâm settlement export is missing: sam_calculate_settlement";
    return { used: false, value: null };
  }
  try {
    const value = fn(room || {}, Number(now));
    samEngineLastError = null;
    return { used: true, value };
  } catch (error) {
    samEngineLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function trySamFinishRoom(room, winnerUid, reason = "normal", now = Date.now()) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const fn = gameCoreNative.mod.sam_finish_room || gameCoreNative.mod.samFinishRoom;
  if (typeof fn !== "function") {
    samEngineLastError = "Rust Sâm settlement export is missing: sam_finish_room";
    return { used: false, value: null };
  }
  try {
    const value = fn(room || {}, String(winnerUid || ""), String(reason || "normal"), Number(now));
    samEngineLastError = null;
    return { used: true, value };
  } catch (error) {
    samEngineLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getSamSettlementDiagnostics() {
  const enabled = true;
  const calculate = gameCoreNative.mod?.sam_calculate_settlement || gameCoreNative.mod?.samCalculateSettlement;
  const finish = gameCoreNative.mod?.sam_finish_room || gameCoreNative.mod?.samFinishRoom;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && typeof calculate === "function" && typeof finish === "function",
    lastError: samEngineLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}


let textStyleLastError = null;


let commandCoreLastError = null;

function tryCommandCoreOperation(operation, payload = {}) {
  if (!commandParserNative.ok) return { used: false, value: null };
  const run = commandParserNative.mod.command_audit_operation ||
    commandParserNative.mod.commandAuditOperation;
  if (typeof run !== "function") {
    commandCoreLastError = "Rust command-core export is missing: " + operation;
    return { used: false, value: null };
  }
  try {
    const raw = run(String(operation || ""), JSON.stringify(payload ?? {}));
    const value = JSON.parse(String(raw));
    commandCoreLastError = null;
    return { used: true, value };
  } catch (error) {
    commandCoreLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function tryCommandAuditOperation(operation, payload = {}) {
  if (process.env.JT_RUST_COMMAND_AUDIT === "0") return { used: false, value: null };
  return tryCommandCoreOperation(operation, payload);
}

function getCommandCoreDiagnostics() {
  const run = commandParserNative.ok
    ? commandParserNative.mod.command_audit_operation ||
      commandParserNative.mod.commandAuditOperation
    : null;
  return {
    loaded: commandParserNative.ok,
    enabled: true,
    active: typeof run === "function",
    lastError: commandCoreLastError,
    loadError: commandParserNative.ok ? null : String(commandParserNative.err?.message || commandParserNative.err)
  };
}

function getCommandAuditDiagnostics() {
  const diagnostics = getCommandCoreDiagnostics();
  return { ...diagnostics, enabled: process.env.JT_RUST_COMMAND_AUDIT !== "0",
    active: process.env.JT_RUST_COMMAND_AUDIT !== "0" && diagnostics.active };
}

function parseCommandFallback(messageText, prefix) {
  if (
    typeof messageText !== "string" ||
    typeof prefix !== "string" ||
    prefix.length === 0 ||
    !messageText.startsWith(prefix)
  ) {
    return { matched: false, command: "", args: [] };
  }

  const remainder = messageText.slice(prefix.length).trim();
  if (!remainder) return { matched: true, command: "", args: [] };

  const parts = remainder.split(/\s+/);
  return {
    matched: true,
    command: String(parts.shift() || "").toLowerCase(),
    args: parts
  };
}

let commandParserLastError = null;

function parseCommand(messageText, prefix) {
  const fallback = () => parseCommandFallback(messageText, prefix);
  if (process.env.JT_RUST_COMMAND_PARSER === "0" || !commandParserNative.ok) return fallback();

  const parser = commandParserNative.mod.parse_command || commandParserNative.mod.parseCommand;
  if (typeof parser !== "function") {
    commandParserLastError = "Rust command parser export is missing";
    return fallback();
  }

  try {
    const parsed = parser(messageText, prefix);
    if (!parsed || typeof parsed.matched !== "boolean" ||
        typeof parsed.command !== "string" || !Array.isArray(parsed.args)) {
      throw new Error("Rust command parser returned an invalid result");
    }
    commandParserLastError = null;
    return {
      matched: parsed.matched,
      command: parsed.command,
      args: parsed.args.map(value => String(value))
    };
  } catch (error) {
    commandParserLastError = String(error?.stack || error?.message || error);
    return fallback();
  }
}

function getCommandParserDiagnostics() {
  const parser = commandParserNative.ok
    ? commandParserNative.mod.parse_command || commandParserNative.mod.parseCommand
    : null;
  const enabled = process.env.JT_RUST_COMMAND_PARSER !== "0";
  return {
    loaded: commandParserNative.ok,
    enabled,
    active: enabled && typeof parser === "function",
    exports: commandParserNative.ok ? Object.keys(commandParserNative.mod || {}) : [],
    loadError: commandParserNative.ok ? null : String(commandParserNative.err?.message || commandParserNative.err),
    lastError: commandParserLastError
  };
}


let gameCoreLastError = null;

function runCaroNative(exportNames, args) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const names = Array.isArray(exportNames) ? exportNames : [exportNames];
  const fn = names.map(name => gameCoreNative.mod[name]).find(value => typeof value === "function");
  if (typeof fn !== "function") {
    gameCoreLastError = "Rust game core export is missing: " + names.join("/");
    return { used: false, value: null };
  }
  try {
    const value = fn(...args);
    gameCoreLastError = null;
    return { used: true, value };
  } catch (error) {
    gameCoreLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function tryCaroCheckWinner(board, cellIndex, symbol) {
  return runCaroNative(["caro_check_winner", "caroCheckWinner"], [board, cellIndex, symbol]);
}

function tryCaroEvaluateMove(board, cellIndex, symbol) {
  return runCaroNative(["caro_evaluate_move", "caroEvaluateMove"], [board, cellIndex, symbol]);
}

function tryCaroChooseAiMove(board, aiSymbol) {
  return runCaroNative(["caro_choose_ai_move", "caroChooseAiMove"], [board, aiSymbol]);
}

function getGameCoreDiagnostics() {
  const exports = gameCoreNative.ok ? Object.keys(gameCoreNative.mod || {}) : [];
  const required = [
    ["caro_check_winner", "caroCheckWinner"],
    ["caro_evaluate_move", "caroEvaluateMove"],
    ["caro_choose_ai_move", "caroChooseAiMove"]
  ];
  const complete = required.every(names => names.some(name => typeof gameCoreNative.mod?.[name] === "function"));
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && gameCoreNative.ok && complete,
    exports,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err),
    lastError: gameCoreLastError
  };
}

function runNoituNative(exportNames, value) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const names = Array.isArray(exportNames) ? exportNames : [exportNames];
  const fn = names.map(name => gameCoreNative.mod[name]).find(item => typeof item === "function");
  if (typeof fn !== "function") {
    noituEngineLastError = "Rust Nối Từ export is missing: " + names.join("/");
    return { used: false, value: null };
  }
  try {
    const result = fn(String(value || ""));
    noituEngineLastError = null;
    return { used: true, value: result };
  } catch (error) {
    noituEngineLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function tryNoituNormalizeSyllable(value) {
  return runNoituNative(["noitu_normalize_syllable", "noituNormalizeSyllable"], value);
}

function tryNoituNormalizePhrase(value) {
  return runNoituNative(["noitu_normalize_phrase", "noituNormalizePhrase"], value);
}

function tryNoituParsePhrase(value) {
  return runNoituNative(["noitu_parse_phrase", "noituParsePhrase"], value);
}

function tryNoituAiOperation(operation, payload = {}) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const run = gameCoreNative.mod.noitu_ai_operation ||
    gameCoreNative.mod.noituAiOperation;
  if (typeof run !== "function") {
    noituAiLastError = "Rust Nối Từ AI export is missing";
    return { used: false, value: null };
  }
  try {
    const value = run(String(operation || ""), payload || {});
    noituAiLastError = null;
    return { used: true, value };
  } catch (error) {
    noituAiLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getNoituAiDiagnostics() {
  const enabled = true;
  const run = gameCoreNative.ok
    ? gameCoreNative.mod.noitu_ai_operation || gameCoreNative.mod.noituAiOperation
    : null;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && typeof run === "function",
    lastError: noituAiLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function tryNoituSessionOperation(operation, payload = {}) {
  if (!gameCoreNative.ok) {
    return { used: false, value: null };
  }
  const run = gameCoreNative.mod.noitu_session_operation ||
    gameCoreNative.mod.noituSessionOperation;
  if (typeof run !== "function") {
    noituSessionLastError = "Rust Nối Từ session export is missing";
    return { used: false, value: null };
  }
  try {
    const value = run(String(operation || ""), payload || {});
    if (!value || typeof value !== "object" || !value.session) {
      throw new Error("Rust Nối Từ session operation returned an invalid result");
    }
    noituSessionLastError = null;
    return { used: true, value };
  } catch (error) {
    noituSessionLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}


function tryNoituServiceOperation(operation, payload = {}) {
  if (!noituServiceManager) {
    return { used: false, value: null };
  }
  try {
    const value = noituServiceManager.execute(String(operation || ""), payload || {});
    noituServiceLastError = null;
    return { used: true, value };
  } catch (error) {
    noituServiceLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getNoituServiceDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(noituServiceManager) &&
      typeof noituServiceManager.execute === "function",
    lastError: noituServiceLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function tryNoituQuickServiceOperation(operation, payload = {}) {
  if (!noituQuickServiceManager) {
    return { used: false, value: null };
  }
  try {
    const value = noituQuickServiceManager.execute(String(operation || ""), payload || {});
    noituQuickServiceLastError = null;
    return { used: true, value };
  } catch (error) {
    noituQuickServiceLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getNoituQuickServiceDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(noituQuickServiceManager) &&
      typeof noituQuickServiceManager.execute === "function",
    lastError: noituQuickServiceLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function tryNoituRoomOperation(operation, payload = {}) {
  if (!noituRoomManager) {
    return { used: false, value: null };
  }
  try {
    const value = noituRoomManager.execute(String(operation || ""), payload || {});
    noituRoomLastError = null;
    return { used: true, value };
  } catch (error) {
    noituRoomLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getNoituRoomDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(noituRoomManager) &&
      typeof noituRoomManager.execute === "function",
    lastError: noituRoomLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function tryCaroServiceOperation(operation, payload = {}) {
  if (!caroServiceManager) {
    return { used: false, value: null };
  }
  try {
    const value = caroServiceManager.execute(String(operation || ""), payload || {});
    caroServiceLastError = null;
    return { used: true, value };
  } catch (error) {
    caroServiceLastError = String(error?.stack || error?.message || error);
    return { used: false, value: null };
  }
}

function getCaroServiceDiagnostics() {
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && Boolean(caroServiceManager) &&
      typeof caroServiceManager.execute === "function",
    lastError: caroServiceLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function getNoituEngineDiagnostics() {
  const required = [
    ["noitu_normalize_syllable", "noituNormalizeSyllable"],
    ["noitu_normalize_phrase", "noituNormalizePhrase"],
    ["noitu_parse_phrase", "noituParsePhrase"],
    ["noitu_session_operation", "noituSessionOperation"]
  ];
  const complete = required.every(names => names.some(name => typeof gameCoreNative.mod?.[name] === "function"));
  const enabled = true;
  return {
    loaded: gameCoreNative.ok,
    enabled,
    active: enabled && gameCoreNative.ok && complete,
    lastError: noituSessionLastError || noituEngineLastError,
    loadError: gameCoreNative.ok ? null : String(gameCoreNative.err?.message || gameCoreNative.err)
  };
}

function randomColorStyles(text, colors, excludedRanges = []) {
  if (!textStyleNative.ok) return null;
  const colorizer = textStyleNative.mod.random_color_styles ||
    textStyleNative.mod.randomColorStyles;
  if (typeof colorizer !== "function") {
    textStyleLastError = "Rust addon missing random_color_styles export; exports=" +
      Object.keys(textStyleNative.mod || {}).join(",");
    return null;
  }
  try {
    textStyleLastError = null;
    return colorizer(
      String(text ?? ""),
      Array.isArray(colors) ? colors.map(String) : [],
      Array.isArray(excludedRanges) ? excludedRanges : []
    );
  } catch (error) {
    textStyleLastError = String(error?.stack || error?.message || error);
    return null;
  }
}

function getTextStyleDiagnostics() {
  return {
    loaded: textStyleNative.ok,
    exports: textStyleNative.ok ? Object.keys(textStyleNative.mod || {}) : [],
    loadError: textStyleNative.ok ? null : String(textStyleNative.err?.message || textStyleNative.err),
    lastError: textStyleLastError
  };
}


let stickerCompositorLastError = null;

async function composeStaticCircleSticker(options) {
  if (process.env.JT_RUST_STICKER_COMPOSITOR === "0" || !stickerNative.ok) return null;
  const compositor = stickerNative.mod.compose_static_circle_sticker ||
    stickerNative.mod.composeStaticCircleSticker;
  if (typeof compositor !== "function") {
    stickerCompositorLastError = "Rust sticker addon does not export compose_static_circle_sticker";
    return null;
  }
  try {
    const result = await compositor(options);
    if (!result || !result.buffer || result.format !== "webp") {
      throw new Error("Rust circle compositor returned an invalid result");
    }
    stickerCompositorLastError = null;
    return result;
  } catch (error) {
    stickerCompositorLastError = String(error?.stack || error?.message || error);
    return null;
  }
}

function getStickerDiagnostics() {
  const compositor = stickerNative.ok
    ? stickerNative.mod.compose_static_circle_sticker || stickerNative.mod.composeStaticCircleSticker
    : null;
  const enabled = process.env.JT_RUST_STICKER_COMPOSITOR !== "0";
  return {
    loaded: stickerNative.ok,
    enabled,
    active: enabled && typeof compositor === "function",
    exports: stickerNative.ok ? Object.keys(stickerNative.mod || {}) : [],
    loadError: stickerNative.ok ? null : String(stickerNative.err?.message || stickerNative.err),
    lastError: stickerCompositorLastError
  };
}

function wrap(fn) {
  return async function (options) {
    let lastErr;
    if (fn.native && fn.native.mod) {
      try { return fn.native.mod[fn.name](options); } catch (err) { lastErr = err; }
    }
    if (fn.fallback) { return fn.fallback(options); }
    throw lastErr || new Error("native module unavailable and no js fallback");
  };
}

async function jsEncodeWebp(options) {
  const Jimp = require("jimp");
  const image = await Jimp.read(options.buffer);
  const w = options.width || image.getWidth();
  const h = options.height || image.getHeight();
  image.scaleToFit(w, h);
  const buf = await image.getBufferAsync(Jimp.MIME_PNG);
  return { buffer: buf, format: "png", width: image.getWidth(), height: image.getHeight(), size: buf.length };
}

async function jsEncodeGif(options) {
  return jsEncodeWebp(options);
}

async function jsEncodeSticker(options) {
  return jsEncodeWebp(options);
}

async function jsRenderCard(options) {
  const { createCanvas } = require("canvas");
  const width = options.width || 1000;
  const height = options.height || 800;
  const canvas = createCanvas(width, height);
  const ctx = canvas.getContext("2d");
  ctx.fillStyle = options.theme ? "#0b0e14" : "#0b0e14";
  ctx.fillRect(0, 0, width, height);
  ctx.fillStyle = "#eef2f8";
  ctx.font = "bold 48px sans-serif";
  ctx.fillText(options.title || "JOHN TRAN", 56, 120);
  if (options.subtitle) {
    ctx.font = "26px sans-serif";
    ctx.fillStyle = "#8b98ad";
    ctx.fillText(options.subtitle, 56, 170);
  }
  const buf = canvas.toBuffer("image/png");
  return { buffer: buf, format: "png", width, height, size: buf.length };
}

async function jsProbe(input) {
  const ffmpeg = require("fluent-ffmpeg");
  ffmpeg.setFfmpegPath(require("ffmpeg-static"));
  return new Promise((resolve, reject) => {
    ffmpeg.ffprobe(input, (err, meta) => {
      if (err) return reject(err);
      const v = meta.streams.find((s) => s.codec_type === "video");
      resolve({
        duration: meta.duration || 0,
        width: v ? v.width : null,
        height: v ? v.height : null,
        codec: v ? v.codec_name : null,
        bitrate: meta.format ? meta.format.bit_rate || 0 : 0,
      });
    });
  });
}

async function jsDecodeFrame(input, timeSeconds) {
  const ffmpeg = require("fluent-ffmpeg");
  ffmpeg.setFfmpegPath(require("ffmpeg-static"));
  return new Promise((resolve, reject) => {
    const seek = timeSeconds != null ? timeSeconds : 0;
    ffmpeg(input)
      .seekInput(seek)
      .frames(1)
      .noAudio()
      .outputFormat("image2pipe")
      .output("pipe:1", { vcodec: "png" })
      .on("error", reject)
      .on("end", () => {})
      .on("data", (chunk) => {
        resolve({ buffer: chunk, width: 0, height: 0, format: "png", size: chunk.length });
      })
      .run();
  });
}

async function jsEncode(input, output) {
  const ffmpeg = require("fluent-ffmpeg");
  ffmpeg.setFfmpegPath(require("ffmpeg-static"));
  return new Promise((resolve, reject) => {
    ffmpeg(input).output(output).on("error", reject).on("end", () => resolve({ output, size: 0, duration: 0 })).run();
  });
}

function getZaloWireDiagnostics() {
  const decoder = zaloWireNative.ok ? zaloWireNative.mod.decodeZaloEventPayload : null;
  const enabled = process.env.JT_RUST_ZALO_WIRE !== "0";
  return {
    loaded: zaloWireNative.ok,
    enabled,
    active: enabled && typeof decoder === "function",
    loadError: zaloWireNative.ok ? null : String(zaloWireNative.err?.message || zaloWireNative.err)
  };
}

const nativeApi = {
  encodeWebp: wrap({ name: "encode_webp", native: stickerNative, fallback: jsEncodeWebp }),
  encodeGif: wrap({ name: "encode_gif", native: stickerNative, fallback: jsEncodeGif }),
  encodeSticker: wrap({ name: "encode_sticker", native: stickerNative, fallback: jsEncodeSticker }),
  renderCard: wrap({ name: "render_card", native: canvasNative, fallback: jsRenderCard }),
  probe: wrap({ name: "probe", native: ffmpegNative, fallback: (o) => jsProbe(o) }),
  decodeFrame: wrap({ name: "decode_frame", native: ffmpegNative, fallback: (o) => jsDecodeFrame(o.input, o.timeSeconds) }),
  encode: wrap({ name: "encode", native: ffmpegNative, fallback: (o) => jsEncode(o.input, o.output) }),
  decodeZaloEventPayload: zaloWireNative.ok && typeof zaloWireNative.mod.decodeZaloEventPayload === 'function' ? zaloWireNative.mod.decodeZaloEventPayload : null,
  getZaloWireDiagnostics,
  randomColorStyles,
  getTextStyleDiagnostics,
  composeStaticCircleSticker,
  getStickerDiagnostics,
  parseCommand,
  getCommandParserDiagnostics,
  tryCommandAuditOperation,
  getCommandAuditDiagnostics,
  tryCommandCoreOperation,
  getCommandCoreDiagnostics,
  tryCaroCheckWinner,
  tryCaroEvaluateMove,
  tryCaroChooseAiMove,
  getGameCoreDiagnostics,
  tryNoituNormalizeSyllable,
  tryNoituNormalizePhrase,
  tryNoituParsePhrase,
  tryNoituAiOperation,
  getNoituAiDiagnostics,
  tryNoituSessionOperation,
  getNoituEngineDiagnostics,
  tryNoituRoomOperation,
  getNoituRoomDiagnostics,
  tryNoituServiceOperation,
  getNoituServiceDiagnostics,
  tryNoituQuickServiceOperation,
  getNoituQuickServiceDiagnostics,
  tryCaroServiceOperation,
  getCaroServiceDiagnostics,
  trySamOperation,
  getSamEngineDiagnostics,
  trySamCalculateSettlement,
  trySamFinishRoom,
  getSamSettlementDiagnostics,
  trySamServiceOperation,
  getSamServiceDiagnostics,
  tryTlmnOperation,
  getTlmnEngineDiagnostics,
  tryTlmnServiceOperation,
  getTlmnServiceDiagnostics,
  tryGhepchuServiceOperation,
  getGhepchuServiceDiagnostics,
  tryListenerPolicyOperation,
  getListenerPolicyDiagnostics,
  tryGroupStateOperation,
  getGroupStateDiagnostics,
  tryCommandRegistryOperation,
  getCommandRegistryDiagnostics,
  tryEventRegistryOperation,
  getEventRegistryDiagnostics,
  tryMenuGroupOperation,
  getMenuGroupDiagnostics,
  tryAvatarOperation,
  getAvatarParserDiagnostics,
  tryErrorJournalRedact,
  getErrorJournalDiagnostics,
  tryRecoveryResourceAlerts,
  getRecoveryPolicyDiagnostics,
  tryConfigCoreOperation,
  getConfigCoreDiagnostics,
  tryStorageSchemaOperation,
  getStorageSchemaDiagnostics,
  NativeJsonStoreWriter: typeof domainCoreNative.mod?.NativeJsonStoreWriter === "function"
    ? domainCoreNative.mod.NativeJsonStoreWriter
    : null,
  NativeJsonWriterScheduler: typeof domainCoreNative.mod?.NativeJsonWriterScheduler === "function"
    ? domainCoreNative.mod.NativeJsonWriterScheduler
    : null,
  NativeJsonWriterCoordinator: typeof domainCoreNative.mod?.NativeJsonWriterCoordinator === "function"
    ? domainCoreNative.mod.NativeJsonWriterCoordinator
    : null,
  NativeJsonWriterQueue: typeof domainCoreNative.mod?.NativeJsonWriterQueue === "function"
    ? domainCoreNative.mod.NativeJsonWriterQueue
    : null,
  NativeGameTimerScheduler: typeof gameCoreNative.mod?.NativeGameTimerScheduler === "function"
    ? gameCoreNative.mod.NativeGameTimerScheduler
    : null,
  NativeLruCacheManager: typeof domainCoreNative.mod?.NativeLruCacheManager === "function"
    ? domainCoreNative.mod.NativeLruCacheManager
    : null,
  NativeMessageCacheMutationQueue: typeof domainCoreNative.mod?.NativeMessageCacheMutationQueue === "function"
    ? domainCoreNative.mod.NativeMessageCacheMutationQueue
    : null,
  NativeMessageCacheStore: typeof domainCoreNative.mod?.NativeMessageCacheStore === "function"
    ? domainCoreNative.mod.NativeMessageCacheStore
    : null,
  NativeJobQueueScheduler: typeof domainCoreNative.mod?.NativeJobQueueScheduler === "function"
    ? domainCoreNative.mod.NativeJobQueueScheduler
    : null,
  NativeJobRetryScheduler: typeof domainCoreNative.mod?.NativeJobRetryScheduler === "function"
    ? domainCoreNative.mod.NativeJobRetryScheduler
    : null,
  NativeThreadQueueScheduler: typeof domainCoreNative.mod?.NativeThreadQueueScheduler === "function"
    ? domainCoreNative.mod.NativeThreadQueueScheduler
    : null,
  getAvailableCpuCount: typeof domainCoreNative.mod?.getAvailableCpuCount === "function"
    ? domainCoreNative.mod.getAvailableCpuCount
    : null,
  resolveFfmpegThreads: typeof domainCoreNative.mod?.resolveFfmpegThreads === "function"
    ? domainCoreNative.mod.resolveFfmpegThreads
    : null,
  resolveHeavyMediaConcurrency: typeof domainCoreNative.mod?.resolveHeavyMediaConcurrency === "function"
    ? domainCoreNative.mod.resolveHeavyMediaConcurrency
    : null,
  resolveGlobalJobConcurrency: typeof domainCoreNative.mod?.resolveGlobalJobConcurrency === "function"
    ? domainCoreNative.mod.resolveGlobalJobConcurrency
    : null,
  resolveWorkerPoolSize: typeof domainCoreNative.mod?.resolveWorkerPoolSize === "function"
    ? domainCoreNative.mod.resolveWorkerPoolSize
    : null,
  tryRequesterOperation,
  getRequesterGreetingDiagnostics,
  tryAntiProtectionOperation,
  getAntiProtectionDiagnostics,
  tryPermissionPolicyOperation,
  getPermissionPolicyDiagnostics,
  tryRestartPlan,
  getRestartPolicyDiagnostics,
  trySoundCloudExtractClientId,
  trySoundCloudExtractScriptAttributes,
  getSoundCloudParserDiagnostics,
  tryRequestBoundedInteger,
  tryResolveHttpRequestPolicy,
  getHttpRequestPolicyDiagnostics,
  NativeSlidingWindowLimiter: domainCoreNative.ok ? domainCoreNative.mod.NativeSlidingWindowLimiter : null,
  NativeEventRegistryManager: domainCoreNative.ok ? domainCoreNative.mod.NativeEventRegistryManager : null,
  NativeCooldownManager: domainCoreNative.ok ? domainCoreNative.mod.NativeCooldownManager : null,
  getCooldownManagerDiagnostics,
  getRateLimiterDiagnostics,
  __test: { parseCommandFallback },
  nativeAvailable: {
    sticker: stickerNative.ok,
    canvas: canvasNative.ok,
    ffmpeg: ffmpegNative.ok,
    textStyle: textStyleNative.ok,
    commandParser: commandParserNative.ok,
    gameCore: gameCoreNative.ok,
    domainCore: domainCoreNative.ok,
    zaloWire: zaloWireNative.ok,
  },
  loadErrors: {
    sticker: stickerNative.ok ? null : String(stickerNative.err && stickerNative.err.message),
    canvas: canvasNative.ok ? null : String(canvasNative.err && canvasNative.err.message),
    ffmpeg: ffmpegNative.ok ? null : String(ffmpegNative.err && ffmpegNative.err.message),
    textStyle: textStyleNative.ok ? null : String(textStyleNative.err && textStyleNative.err.message),
    commandParser: commandParserNative.ok ? null : String(commandParserNative.err && commandParserNative.err.message),
    gameCore: gameCoreNative.ok ? null : String(gameCoreNative.err && gameCoreNative.err.message),
    domainCore: domainCoreNative.ok ? null : String(domainCoreNative.err && domainCoreNative.err.message),
    zaloWire: zaloWireNative.ok ? null : String(zaloWireNative.err && zaloWireNative.err.message),
  },
};

module.exports = nativeApi;
