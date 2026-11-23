"use strict";

/**
 * Wait until a specific mutation revision is durably persisted.
 *
 * flushSnapshot() may join an automatic flush which started before this
 * barrier was received. That older snapshot can complete successfully while
 * still being behind targetRevision, so always re-read the persisted
 * watermark and flush again when necessary.
 */
async function flushUntilRevision({
  targetRevision,
  currentRevision,
  persistedRevision,
  flushSnapshot
}) {
  const target = Number(targetRevision);
  if (!Number.isSafeInteger(target) || target < 0) {
    throw new Error("JSON writer flush barrier target must be a non-negative safe integer");
  }

  while (persistedRevision() < target) {
    const current = Number(currentRevision());
    if (!Number.isSafeInteger(current) || current < target) {
      throw new Error(
        "JSON writer flush barrier target " + target +
        " is ahead of applied revision " + current
      );
    }

    const before = Number(persistedRevision());
    await flushSnapshot(target);
    const after = Number(persistedRevision());

    if (!Number.isSafeInteger(after) || after <= before) {
      throw new Error(
        "JSON writer flush completed without advancing the persisted revision"
      );
    }
  }

  return persistedRevision();
}

module.exports = { flushUntilRevision };
