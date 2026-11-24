"use strict";

function createGhepchuRustAdapter(helpers, nativeCore) {
  const sessions = new Map();

  function diagnostics() {
    return nativeCore.getGhepchuServiceDiagnostics?.() || { active: false };
  }

  function invoke(operation, payload = {}) {
    const response = nativeCore.tryGhepchuServiceOperation(operation, payload);
    if (!response?.used) {
      const status = diagnostics();
      throw new Error("Rust Ghép Chữ service is not available: " +
        (status.lastError || status.loadError || "native manager is inactive"));
    }
    return response.value;
  }

  function applySession(raw, target = null, replace = false) {
    if (!raw || typeof raw !== "object" || Array.isArray(raw)) return null;
    const key = String(raw.threadId || "");
    if (!key) return null;
    const current = target || (replace ? null : sessions.get(key)) || null;
    const next = { ...raw };
    const usedValues = Array.isArray(raw.usedAnswers) ? raw.usedAnswers.map(String) : [];
    if (current) {
      if (current.usedAnswers instanceof Set) {
        current.usedAnswers.clear();
        for (const answer of usedValues) current.usedAnswers.add(answer);
        next.usedAnswers = current.usedAnswers;
      } else {
        next.usedAnswers = new Set(usedValues);
      }
      Object.assign(current, next);
      sessions.set(key, current);
      return current;
    }
    next.usedAnswers = new Set(usedValues);
    sessions.set(key, next);
    return next;
  }

  function get(threadId, options = {}) {
    const key = String(threadId || "");
    if (!key) return null;
    const cached = sessions.get(key);
    if (cached && options?.refresh !== true) return cached;
    const raw = invoke("get", { threadId: key });
    if (!raw) {
      sessions.delete(key);
      return null;
    }
    return applySession(raw, cached || null);
  }

  function remainingSeconds(session, now = Date.now()) {
    if (!session) return 0;
    return Math.max(0, Math.ceil((Number(session.endsAt) - Number(now)) / 1000));
  }

  function isBusy(threadId, now = Date.now()) {
    const key = String(threadId || "");
    // Keep the live in-process session as the compatibility view: the Zalo
    // command layer temporarily sets flags such as replyPending, and tests /
    // callers can shorten endsAt without issuing a state transition.
    const session = sessions.get(key) || get(key);
    if (!session) return false;
    return session.status === "starting" ||
      (session.status === "active" &&
        (session.processing === true || session.replyPending === true ||
         remainingSeconds(session, now) > 0));
  }

  async function start(threadId, playerId, playerName = "Người chơi", avatarUrl = "", options = {}) {
    const key = String(threadId || "").trim();
    const uid = String(playerId || "").trim();
    if (!key || !uid) return { ok: false, code: "INVALID_CONTEXT" };
    const now = Number(options.now) || Date.now();
    const reservation = invoke("reserve_start", {
      threadId: key,
      playerId: uid,
      playerName: String(playerName || "Người chơi").slice(0, 32),
      avatarUrl: String(avatarUrl || ""),
      now
    });
    if (!reservation?.ok) {
      const session = reservation?.session ? applySession(reservation.session) : null;
      return { ...reservation, session };
    }

    let session = applySession(reservation.session, null, true);
    const token = String(session?.sessionToken || "");
    if (!token) {
      invoke("fail_start", { threadId: key, sessionToken: "" });
      return { ok: false, code: "INVALID_SESSION_TOKEN", session: get(key) };
    }
    try {
      const prepared = helpers.preparePuzzle(session, options);
      await Promise.resolve();
      const activated = invoke("activate", {
        threadId: key,
        sessionToken: token,
        puzzle: prepared.puzzle,
        now
      });
      if (!activated?.ok) {
        const current = activated?.session ? applySession(activated.session) : get(key);
        return { ok: false, code: "CANCELLED", session: current || session };
      }
      session = applySession(activated.session, session);
      return { ok: true, session };
    } catch (error) {
      invoke("fail_start", { threadId: key, sessionToken: token });
      throw error;
    }
  }

  async function submit(threadId, playerId, answer, options = {}) {
    const key = String(threadId || "");
    const current = sessions.get(key) || null;
    const now = Number(options.now) || Date.now();
    const begun = invoke("begin_submit", {
      threadId: key,
      playerId: String(playerId || ""),
      answer: String(answer || ""),
      now
    });
    if (begun?.code === "NO_GAME" && !begun.session) {
      sessions.delete(key);
      return { ok: false, code: "NO_GAME" };
    }
    const session = begun?.session ? applySession(begun.session, current) : current;
    if (begun?.code !== "PREPARE_NEXT") {
      return {
        ...begun,
        session,
        ...(begun?.code === "WRONG" ? { remaining: remainingSeconds(session, now) } : {})
      };
    }

    try {
      const prepared = helpers.preparePuzzle(session, options);
      await Promise.resolve();
      const advanced = invoke("advance", {
        threadId: key,
        sessionToken: String(session.sessionToken),
        puzzle: prepared.puzzle,
        now
      });
      if (!advanced?.ok) {
        const latest = advanced?.session ? applySession(advanced.session) : get(key);
        return { ok: false, code: "CANCELLED", session: latest || session };
      }
      const updated = applySession(advanced.session, session);
      return {
        ok: true,
        code: "CORRECT",
        completedAnswer: String(begun.completedAnswer || ""),
        points: Number(begun.points) || helpers.CORRECT_POINTS,
        session: updated,
        remaining: remainingSeconds(updated, now)
      };
    } catch (error) {
      invoke("abort_processing", { threadId: key, sessionToken: String(session.sessionToken) });
      throw error;
    }
  }

  async function skip(threadId, playerId, options = {}) {
    const key = String(threadId || "");
    const current = sessions.get(key) || null;
    const now = Number(options.now) || Date.now();
    const begun = invoke("begin_skip", {
      threadId: key,
      playerId: String(playerId || ""),
      now
    });
    if (begun?.code === "NO_GAME" && !begun.session) {
      sessions.delete(key);
      return { ok: false, code: "NO_GAME" };
    }
    const session = begun?.session ? applySession(begun.session, current) : current;
    if (begun?.code !== "PREPARE_NEXT") {
      return { ...begun, session };
    }

    try {
      const prepared = helpers.preparePuzzle(session, options);
      await Promise.resolve();
      const advanced = invoke("advance", {
        threadId: key,
        sessionToken: String(session.sessionToken),
        puzzle: prepared.puzzle,
        now
      });
      if (!advanced?.ok) {
        const latest = advanced?.session ? applySession(advanced.session) : get(key);
        return { ok: false, code: "CANCELLED", session: latest || session };
      }
      const updated = applySession(advanced.session, session);
      return {
        ok: true,
        code: "SKIPPED",
        skippedAnswer: String(begun.skippedAnswer || ""),
        session: updated,
        remaining: remainingSeconds(updated, now)
      };
    } catch (error) {
      invoke("abort_processing", { threadId: key, sessionToken: String(session.sessionToken) });
      throw error;
    }
  }

  function finish(threadId, now = Date.now()) {
    const key = String(threadId || "");
    const current = sessions.get(key) || null;
    const result = invoke("finish", { threadId: key, now: Number(now) || Date.now() });
    if (!result) {
      sessions.delete(key);
      return null;
    }
    return applySession(result, current);
  }

  function scheduleExpiry(threadId, now = Date.now()) {
    const key = String(threadId || "");
    const result = invoke("schedule_expiry", {
      threadId: key,
      now: Number.isFinite(Number(now)) ? Number(now) : Date.now()
    });
    if (!result?.session) return null;
    const session = applySession(result.session, get(key));
    return {
      deadlineAt: Number(result.deadlineAt),
      token: Number(result.timeoutToken),
      session
    };
  }

  function expire(threadId, deadlineAt, token, now = Date.now()) {
    const key = String(threadId || "");
    const result = invoke("expire", {
      threadId: key,
      expectedDeadlineAt: Number(deadlineAt),
      expectedTimeoutToken: Number(token),
      now: Number.isFinite(Number(now)) ? Number(now) : Date.now()
    });
    if (!result) return null;
    return applySession(result, get(key));
  }

  function updatePlayerProfile(threadId, playerName, avatarUrl = "") {
    const key = String(threadId || "");
    const current = sessions.get(key) || get(key);
    if (!current || !["starting", "active"].includes(current.status)) return null;
    const result = invoke("update_player_profile", {
      threadId: key,
      sessionToken: String(current.sessionToken || ""),
      playerName: String(playerName || "Người chơi").slice(0, 32),
      avatarUrl: String(avatarUrl || "")
    });
    return result ? applySession(result, current) : null;
  }

  function setReplyPending(threadId, pending) {
    const key = String(threadId || "");
    const current = sessions.get(key) || get(key);
    if (!current || current.status !== "active") return false;
    const result = invoke("set_reply_pending", {
      threadId: key,
      sessionToken: String(current.sessionToken || ""),
      pending: Boolean(pending)
    });
    if (!result) return false;
    applySession(result, current);
    return true;
  }

  function stop(threadId, playerId, now = Date.now()) {
    const key = String(threadId || "");
    const current = sessions.get(key) || null;
    const result = invoke("stop", {
      threadId: key,
      playerId: String(playerId || ""),
      now: Number(now) || Date.now()
    });
    if (result?.session) {
      return { ...result, session: applySession(result.session, current) };
    }
    if (result?.code === "NO_GAME" && !result.session) sessions.delete(key);
    return result;
  }

  function remove(threadId) {
    const key = String(threadId || "");
    const removed = Boolean(invoke("remove", { threadId: key }));
    sessions.delete(key);
    return removed;
  }

  function clear() {
    invoke("clear", {});
    sessions.clear();
  }

  return {
    sessions,
    remainingSeconds,
    start,
    get,
    isBusy,
    submit,
    skip,
    finish,
    scheduleExpiry,
    expire,
    updatePlayerProfile,
    setReplyPending,
    stop,
    remove,
    clear,
    getNativeDiagnostics: diagnostics
  };
}

module.exports = { createGhepchuRustAdapter };
