"use strict";

// Rust owns Sâm room state, dealing, turn changes, timeouts and settlement.
// Card rendering remains in the existing command/canvas layer.
const nativeCore = require("../../../../native");
const diagnostics = nativeCore.getSamServiceDiagnostics?.() || { active: false };
if (!diagnostics.active) {
  throw new Error(
    "Rust Sâm service bắt buộc phải được build và kích hoạt: " +
    (diagnostics.lastError || diagnostics.loadError || "native addon chưa hoạt động")
  );
}
module.exports = require("./samRustAdapter");
