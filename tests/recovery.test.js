"use strict";

const test = require("node:test");
const assert = require("node:assert/strict");
const recovery = require("../core/runtime/recovery");
const startListening = require("../core/listen");

test("recovery snapshot reports process resources, queues and a safe-only action policy", () => {
  const snapshot = recovery.collectRecoverySnapshot({
    databaseStatus: {
      driver: "supabase",
      ok: false,
      classified: "network",
      syncError: "temporary connection error",
      retryQueueSize: 2,
      consecutiveFailures: 1
    }
  });

  assert.ok(["healthy", "degraded", "critical"].includes(snapshot.status));
  assert.equal(typeof snapshot.process.cpuPercent, "number");
  assert.equal(typeof snapshot.process.memory.rssBytes, "number");
  assert.equal(typeof snapshot.process.memory.limitBytes, "number");
  assert.equal(typeof snapshot.process.eventLoop.p95Ms, "number");
  assert.equal(snapshot.database.retryQueueSize, 2);
  assert.equal(snapshot.policy.automaticActions, "safe-retry-only");
  assert.equal(snapshot.policy.destructiveActions, false);
  assert.equal(snapshot.policy.groupBotStateChanges, false);
  assert.equal(snapshot.policy.processRestartByResourcePressure, false);
  assert.ok(snapshot.alerts.some(alert => alert.code === "database-degraded"));
});

test("component recovery state is visible and stale state is removed", () => {
  recovery.reportComponent("unit-listener", {
    status: "recovering",
    attempt: 3,
    updatedAt: 100,
    message: "test reconnect"
  });

  const current = recovery.getComponentStates(101);
  assert.ok(current.some(item => item.name === "unit-listener" && item.status === "recovering"));

  const expired = recovery.getComponentStates(100 + 5 * 60 * 1000 + 1);
  assert.equal(expired.some(item => item.name === "unit-listener"), false);
});

test("Recovery resource policy classifies CPU, memory, event-loop and queue alerts in stable order", () => {
  const fixture = {
    cpuPercent: 95, cpuWarnPercent: 85,
    rssRatio: 0.95, rssWarnRatio: 0.8, rssCriticalRatio: 0.92,
    eventLoopP95Ms: 1200, loopWarnMs: 250, loopCriticalMs: 1000,
    pending: 90, maxPending: 100, queueWarnRatio: 0.75,
    workerBacklogs: ["image"], workerCircuits: ["video"], workerPending: 3
  };
  const expected = recovery.__test.buildResourceAlertsFallback(fixture);
  assert.deepEqual(expected.map(item => item.code), [
    "cpu-high", "memory-critical", "event-loop-critical", "job-queue-backlog",
    "worker-queue-backlog", "worker-circuit-open", "worker-queue-pending"
  ]);
});

test("Rust Recovery resource policy matches JavaScript fixtures when enabled", t => {
  if (!recovery.getNativeDiagnostics().loaded) {
    t.skip("Rust domain-core addon is not built");
    return;
  }
  const fixtures = [
    {
      cpuPercent: 95, cpuWarnPercent: 85,
      rssRatio: 0.95, rssWarnRatio: 0.8, rssCriticalRatio: 0.92,
      eventLoopP95Ms: 1200, loopWarnMs: 250, loopCriticalMs: 1000,
      pending: 90, maxPending: 100, queueWarnRatio: 0.75,
      workerBacklogs: ["image"], workerCircuits: ["video"], workerPending: 3
    },
    {
      cpuPercent: 10, cpuWarnPercent: 85,
      rssRatio: 0.2, rssWarnRatio: 0.8, rssCriticalRatio: 0.92,
      eventLoopP95Ms: 1, loopWarnMs: 250, loopCriticalMs: 1000,
      pending: 0, maxPending: 100, queueWarnRatio: 0.75,
      workerBacklogs: [], workerCircuits: [], workerPending: 0
    }
  ];
  const previous = process.env.JT_RUST_RECOVERY_POLICY;
  process.env.JT_RUST_RECOVERY_POLICY = "1";
  try {
    assert.equal(recovery.getNativeDiagnostics().active, true);
    for (const fixture of fixtures) {
      assert.deepEqual(
        recovery.__test.buildResourceAlertsFallback(fixture),
        recovery.buildResourceAlerts(fixture)
      );
    }
  } finally {
    if (previous === undefined) delete process.env.JT_RUST_RECOVERY_POLICY;
    else process.env.JT_RUST_RECOVERY_POLICY = previous;
  }
});

test("listener reconnect backoff grows exponentially, adds jitter, and respects its cap", () => {
  const delay1 = startListening.computeReconnectDelay(1, 1000, 8000, 0.2, () => 0);
  const delay2 = startListening.computeReconnectDelay(2, 1000, 8000, 0.2, () => 1);
  const capped = startListening.computeReconnectDelay(12, 1000, 8000, 0.2, () => 1);

  assert.equal(delay1, 1000);
  assert.equal(delay2, 2400);
  assert.equal(capped, 8000);
});
