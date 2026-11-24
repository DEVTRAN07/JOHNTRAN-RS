"use strict";

const os = require("node:os");
const nativeCore = require("../native");

function boundedInteger(value, fallback, min = 1, max = 4) {
  const parsed = Number(value);
  if (!Number.isSafeInteger(parsed) || parsed < min) return fallback;
  return Math.min(max, parsed);
}

function callNativePolicy(name, args) {
  const operation = nativeCore[name];
  if (typeof operation !== "function") return null;
  try {
    const value = operation(...args);
    return Number.isSafeInteger(value) && value >= 1 ? value : null;
  } catch {
    return null;
  }
}

function getAvailableCpuCount() {
  const nativeValue = callNativePolicy("getAvailableCpuCount", []);
  if (nativeValue !== null) return nativeValue;
  try {
    const available = typeof os.availableParallelism === "function"
      ? os.availableParallelism()
      : os.cpus()?.length;
    return Math.max(1, Math.floor(Number(available) || 1));
  } catch {
    return 1;
  }
}

function resolveFfmpegThreads(env = process.env, cpuCount = getAvailableCpuCount()) {
  const nativeValue = callNativePolicy(
    "resolveFfmpegThreads",
    [Number(env.JT_FFMPEG_THREADS), Number(cpuCount)]
  );
  if (nativeValue !== null) return nativeValue;

  const requested = boundedInteger(env.JT_FFMPEG_THREADS, 1, 1, 4);
  const cpus = Math.max(1, Math.floor(Number(cpuCount) || 1));
  const safeMaximum = Math.max(1, Math.min(4, cpus - 1));
  return Math.min(requested, safeMaximum);
}

function resolveGlobalJobConcurrency(cpuCount = getAvailableCpuCount()) {
  const nativeValue = callNativePolicy("resolveGlobalJobConcurrency", [Number(cpuCount)]);
  if (nativeValue !== null) return nativeValue;
  const cpus = Math.max(1, Math.floor(Number(cpuCount) || 1));
  return Math.max(1, Math.min(4, cpus - 1));
}

function resolveHeavyMediaConcurrency(cpuCount = getAvailableCpuCount()) {
  const nativeValue = callNativePolicy("resolveHeavyMediaConcurrency", [Number(cpuCount)]);
  if (nativeValue !== null) return nativeValue;
  const cpus = Math.max(1, Math.floor(Number(cpuCount) || 1));
  return cpus <= 2 ? 1 : 2;
}

function resolveWorkerPoolSize(requestedSize = 4, cpuCount = getAvailableCpuCount()) {
  const nativeValue = callNativePolicy(
    "resolveWorkerPoolSize",
    [Number(requestedSize), Number(cpuCount)]
  );
  if (nativeValue !== null) return nativeValue;
  const cpus = Math.max(1, Math.floor(Number(cpuCount) || 1));
  const requested = boundedInteger(requestedSize, 1, 1, 16);
  return Math.max(1, Math.min(requested, resolveGlobalJobConcurrency(cpus)));
}

const FFMPEG_THREADS = resolveFfmpegThreads();

module.exports = {
  FFMPEG_THREADS,
  getAvailableCpuCount,
  resolveFfmpegThreads,
  resolveHeavyMediaConcurrency,
  resolveGlobalJobConcurrency,
  resolveWorkerPoolSize
};
