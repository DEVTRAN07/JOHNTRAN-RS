"use strict";

const os = require("os");
const fs = require("fs");
const { monitorEventLoopDelay } = require("node:perf_hooks");
const nativeCore = require("../../native");

const LOOP_RESOLUTION_MS = Math.max(10, Number(process.env.JT_RECOVERY_LOOP_RESOLUTION_MS) || 20);
const LOOP_WARN_MS = Math.max(50, Number(process.env.JT_RECOVERY_LOOP_WARN_MS) || 250);
const LOOP_CRITICAL_MS = Math.max(LOOP_WARN_MS, Number(process.env.JT_RECOVERY_LOOP_CRITICAL_MS) || 1000);
const RSS_WARN_RATIO = clamp(Number(process.env.JT_RECOVERY_RSS_WARN_RATIO) || 0.8, 0.1, 0.99);
const RSS_CRITICAL_RATIO = clamp(Number(process.env.JT_RECOVERY_RSS_CRITICAL_RATIO) || 0.92, RSS_WARN_RATIO, 0.999);
const QUEUE_WARN_RATIO = clamp(Number(process.env.JT_RECOVERY_QUEUE_WARN_RATIO) || 0.75, 0.1, 0.99);
const CPU_WARN_PERCENT = clamp(Number(process.env.JT_RECOVERY_CPU_WARN_PERCENT) || 85, 10, 100);
const COMPONENT_TTL_MS = 5 * 60 * 1000;

function clamp(value, minimum, maximum) {
  return Math.max(minimum, Math.min(maximum, value));
}

function buildResourceAlertsFallback(input = {}) {
  const components = getComponentStates(now);
  const pending = Number(jobs?.global?.pending) || 0;
  const maxPending = Number(jobs?.global?.maxPending) || 0;
  const workerPools = Object.entries(workers || {});
  const workerPending = workerPools.reduce((sum, [, pool]) => sum + (Number(pool.pending) || 0), 0);
  const workerCircuits = workerPools.filter(([, pool]) => pool.circuitOpen === true);
  const workerBacklogs = workerPools.filter(([, pool]) =>
    Number(pool.maxPending) > 0 && Number(pool.pending) >= Number(pool.maxPending) * QUEUE_WARN_RATIO
  );
  const alerts = buildResourceAlerts({
    cpuPercent,
    cpuWarnPercent: CPU_WARN_PERCENT,
    rssRatio,
    rssWarnRatio: RSS_WARN_RATIO,
    rssCriticalRatio: RSS_CRITICAL_RATIO,
    eventLoopP95Ms,
    loopWarnMs: LOOP_WARN_MS,
    loopCriticalMs: LOOP_CRITICAL_MS,
    pending,
    maxPending,
    queueWarnRatio: QUEUE_WARN_RATIO,
    workerBacklogs: workerBacklogs.map(([name]) => name),
    workerCircuits: workerCircuits.map(([name]) => name),
    workerPending
  });

  if (database?.driver === "supabase") {
    if (!database.ok && database.classified === "config") {
      alerts.push({ severity: "critical", code: "database-config", message: database.syncError || "Supabase cần kiểm tra cấu hình hoặc schema." });
    } else if (!database.ok) {
      alerts.push({ severity: "warning", code: "database-degraded", message: database.syncError || "Supabase đang lỗi kết nối; retry theo backoff." });
    }
    if ((Number(database.retryQueueSize) || 0) > 0) {
      alerts.push({
        severity: "warning",
        code: "database-pending-writes",
        message: "Có bản ghi đang chờ đồng bộ lại; dữ liệu local chưa được xác nhận từ Supabase.",
        pending: Number(database.retryQueueSize) || 0
      });
    }
  } else if (database && database.ok === false) {
    alerts.push({ severity: "critical", code: "database-unhealthy", message: database.lastFlushError || database.syncError || database.error || "Database không sẵn sàng." });
  }

  for (const component of components) {
    if (component.status === "critical") {
      alerts.push({ severity: "critical", code: "component-" + component.name, message: component.message || (component.name + " đang lỗi nghiêm trọng.") });
    } else if (component.status === "degraded" || component.status === "recovering") {
      alerts.push({ severity: "warning", code: "component-" + component.name, message: component.message || (component.name + " đang phục hồi.") });
    }
  }

  const status = alerts.some(item => item.severity === "critical")
    ? "critical"
    : alerts.some(item => item.severity === "warning")
      ? "degraded" : "healthy";

  return {
    status,
    checkedAt: new Date(now).toISOString(),
    process: {
      pid: process.pid,
      uptimeSeconds: Math.floor(process.uptime()),
      cpuPercent,
      memory: {
        rssBytes: memory.rss,
        heapUsedBytes: memory.heapUsed,
        heapTotalBytes: memory.heapTotal,
        externalBytes: memory.external,
        limitBytes: memorySnapshot.limitBytes,
        usedBytes: memorySnapshot.usedBytes,
        rssRatio: Number((rssRatio * 100).toFixed(1)),
        source: memorySnapshot.source
      },
      eventLoop: { p95Ms: eventLoopP95Ms, maxMs: eventLoopMaxMs }
    },
    database: database ? {
      driver: database.driver || "unknown",
      ok: database.ok === true,
      consecutiveFailures: Number(database.consecutiveFailures) || 0,
      nextSyncDelayMs: Number(database.nextSyncDelayMs) || null,
      retryQueueSize: Number(database.retryQueueSize) || 0,
      lastSyncAgeMs: Number(database.lastSyncAgeMs) || null,
      classified: database.classified || null
    } : null,
    queues: { jobs: jobs || {}, workers: workers || {}, workerPending },
    components,
    alerts,
    policy: {
      automaticActions: "safe-retry-only",
      destructiveActions: false,
      groupBotStateChanges: false,
      processRestartByResourcePressure: false
    }
  };
}

module.exports = {
  collectRecoverySnapshot,
  reportComponent,
  getComponentStates,
  readCgroupMemory,
  getNativeDiagnostics,
  __test: { buildResourceAlertsFallback },
  LOOP_WARN_MS,
  LOOP_CRITICAL_MS,
  RSS_WARN_RATIO,
  RSS_CRITICAL_RATIO,
  QUEUE_WARN_RATIO,
  CPU_WARN_PERCENT
};
