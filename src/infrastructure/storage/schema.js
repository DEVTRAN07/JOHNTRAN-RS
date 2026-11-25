"use strict";

const nativeCore = require("../../../native");

const STORE_SCHEMA_VERSION = 1;
const STORE_TABLES = Object.freeze(["Users", "Threads", "Metrics", "BotStats", "MediaCache"]);

function isPlainObject(value) {
  if (value === null || typeof value !== "object" || Array.isArray(value)) return false;
  const prototype = Object.getPrototypeOf(value);
  return prototype === Object.prototype || prototype === null;
}

function toStringArray(values) {
  try {
    return Array.from(values, value => String(value));
  } catch {
    return null;
  }
}

function normalizeStoreData(input, tableNames = STORE_TABLES) {
  if (!isPlainObject(input)) {
    throw new Error("Cấu trúc database JSON không hợp lệ");
  }

  const names = toStringArray(tableNames);
  const tableValues = names ? names.map(name => input[name]) : null;
  const nativeSafe = Boolean(names) && tableValues.every(value => value == null || isPlainObject(value));
  const nativeEnabled = process.env.JT_RUST_STORAGE_SCHEMA !== "0";

  // Keep JS object references for callers, but Rust owns schema validation.
  // Send empty table placeholders so no legacy record toJSON() method runs here.
  if (nativeSafe && nativeEnabled) {
    const shape = Object.create(null);
    for (let index = 0; index < names.length; index += 1) {
      shape[names[index]] = tableValues[index] == null ? null : {};
    }
    const serialized = JSON.stringify(shape);
    const result = nativeCore.tryStorageSchemaOperation(
      "storage_normalize_store_data",
      [serialized, names]
    );
    if (!result?.used || typeof result.value !== "string") {
      const diagnostics = nativeCore.getStorageSchemaDiagnostics?.();
      throw new Error(
        "Rust storage schema normalization failed: " +
        (diagnostics?.lastError || diagnostics?.loadError || "native operation unavailable")
      );
    }
    const output = JSON.parse(result.value);
    if (!isPlainObject(output)) {
      throw new Error("Rust storage schema normalization returned an invalid object");
    }
    for (let index = 0; index < names.length; index += 1) {
      output[names[index]] = tableValues[index] == null ? {} : tableValues[index];
    }
    return output;
  }

  // Explicit opt-out remains available for compatibility testing and emergency rollback.
  const output = {};
  for (const name of names || tableNames) {
    const value = input[name];
    if (value != null && !isPlainObject(value)) {
      throw new Error("Bảng " + name + " không phải object hợp lệ");
    }
    output[name] = value || {};
  }
  return output;
}

function countStoreRecords(data, tableNames = Object.keys(data || {})) {
  const names = toStringArray(tableNames);
  const rootLike = isPlainObject(data) || Array.isArray(data);
  const nativeEnabled = process.env.JT_RUST_STORAGE_SCHEMA !== "0";

  if (rootLike && names && nativeEnabled) {
    try {
      // Serialize only table keys, never full user records or toJSON-bearing objects.
      const shape = Object.create(null);
      for (const name of names) {
        const table = data[name];
        shape[name] = isPlainObject(table)
          ? Object.fromEntries(Object.keys(table).map(key => [key, null]))
          : null;
      }
      const serialized = JSON.stringify(shape);
      const result = nativeCore.tryStorageSchemaOperation(
        "storage_count_store_records",
        [serialized, names]
      );
      if (!result?.used) {
        const diagnostics = nativeCore.getStorageSchemaDiagnostics?.();
        throw new Error(
          "Rust storage record count failed: " +
          (diagnostics?.lastError || diagnostics?.loadError || "native operation unavailable")
        );
      }
      return Math.max(0, Number(result.value) || 0);
    } catch (error) {
      if (error?.message?.startsWith("Rust storage record count failed:")) throw error;
      throw new Error("Rust storage record count failed: " + (error?.message || error));
    }
  }

  let count = 0;
  for (const name of names || tableNames) {
    const table = data?.[name];
    if (isPlainObject(table)) count += Object.keys(table).length;
  }
  return count;
}

module.exports = {
  STORE_SCHEMA_VERSION,
  STORE_TABLES,
  isPlainObject,
  normalizeStoreData,
  countStoreRecords,
  getNativeDiagnostics: nativeCore.getStorageSchemaDiagnostics
};
