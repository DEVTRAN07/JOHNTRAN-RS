"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const listenerPolicy = require("../core/runtime/listenerPolicy");
const commandNav = require("../core/handle/handleCommandNav");

test("Rust listener-policy addon exposes menu and generic command navigation operations", t => {
  const diagnostics = listenerPolicy.getNativeDiagnostics();
  if (!diagnostics.active) {
    if (process.env.CI === "true") {
      assert.fail("Rust listener policy is inactive: " +
        (diagnostics.lastError || diagnostics.loadError || "missing N-API export"));
    }
    t.skip("Rust listener policy is not built");
    return;
  }
  assert.ok(diagnostics.exports.includes("listenerIsNavigation"));
  assert.ok(diagnostics.exports.includes("listenerIsCommandNavigation"));
});

test("Rust recognizes menu navigation words and page numbers without changing its token rules", t => {
  if (!listenerPolicy.getNativeDiagnostics().active) {
    t.skip("Rust listener policy is not built");
    return;
  }
  assert.equal(commandNav.isNavigation("menu", "/menu next", "/"), true);
  assert.equal(commandNav.isNavigation("help", "!help previous", "!"), true);
  assert.equal(commandNav.isNavigation("menu2", "/menu2 1", "/"), true);
  assert.equal(commandNav.isNavigation("menu", "/menu 12", "/"), true);
  assert.equal(commandNav.isNavigation("menu", "/menu 123", "/"), false);
  assert.equal(commandNav.isNavigation("menu", "/menu on", "/"), false);
  assert.equal(commandNav.isNavigation("scl", "/scl next", "/"), false);
});

test("Rust recognizes generic command paging words but excludes menu and numeric shortcuts", t => {
  if (!listenerPolicy.getNativeDiagnostics().active) {
    t.skip("Rust listener policy is not built");
    return;
  }
  assert.equal(commandNav.isCommandNav("scl", "/scl next", "/"), true);
  assert.equal(commandNav.isCommandNav("music", "!music prev", "!"), true);
  assert.equal(commandNav.isCommandNav("menu", "/menu next", "/"), false);
  assert.equal(commandNav.isCommandNav("scl", "/scl 2", "/"), false);
  assert.equal(commandNav.isCommandNav("scl", "/scl on", "/"), false);
});

test("Rust command navigation preserves prefix mismatch and JavaScript whitespace behavior", t => {
  if (!listenerPolicy.getNativeDiagnostics().active) {
    t.skip("Rust listener policy is not built");
    return;
  }
  assert.equal(commandNav.isNavigation("menu", "menu next", "/"), true);
  assert.equal(commandNav.isNavigation("menu", "/menu\\uFEFFnext", "/"), true);
  assert.equal(commandNav.isNavigation("menu", "/menu\\u00A02", "/"), true);
  assert.equal(commandNav.isNavigation("menu", "/menu\\u0085next", "/"), false);
});
