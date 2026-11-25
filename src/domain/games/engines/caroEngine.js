"use strict";

// Compatibility adapter only. Caro rules and AI move selection run in Rust.
const nativeCore = require("../../../../native");

const BOARD_SIZE = 16;
const CELL_COUNT = BOARD_SIZE * BOARD_SIZE;
const WIN_LENGTH = 5;

function requireRust(result, operation) {
  if (!result?.used) {
    const diagnostics = nativeCore.getGameCoreDiagnostics?.() || {};
    throw new Error(
      "Rust Caro engine không khả dụng (" + operation + "): " +
      (diagnostics.lastError || diagnostics.loadError || "native addon chưa được build")
    );
  }
  return result.value;
}

function createBoard() {
  return Array(CELL_COUNT).fill(null);
}

function isValidRustBoard(board) {
  return Array.isArray(board) &&
    board.length === CELL_COUNT &&
    board.every(value => value === null || value === "X" || value === "O");
}

function checkWinner(board, cellIndex, symbol) {
  if (!isValidRustBoard(board) ||
      !Number.isInteger(cellIndex) ||
      cellIndex < 0 || cellIndex >= CELL_COUNT ||
      (symbol !== "X" && symbol !== "O")) return false;
  return Boolean(requireRust(
    nativeCore.tryCaroCheckWinner(board, cellIndex, symbol),
    "check_winner"
  ));
}

function placeMove(board, cellNumber, symbol) {
  if (!Array.isArray(board) || board.length !== CELL_COUNT) {
    return { ok: false, code: "INVALID_BOARD" };
  }
  const cell = Number(cellNumber);
  if (!Number.isInteger(cell) || cell < 1 || cell > CELL_COUNT) {
    return { ok: false, code: "OUT_OF_RANGE" };
  }
  if (symbol !== "X" && symbol !== "O") {
    return { ok: false, code: "INVALID_SYMBOL" };
  }
  const index = cell - 1;
  if (board[index] !== null) return { ok: false, code: "OCCUPIED" };
  if (!isValidRustBoard(board)) {
    return { ok: false, code: "INVALID_BOARD" };
  }

  const result = requireRust(
    nativeCore.tryCaroEvaluateMove(board, index, symbol),
    "evaluate_move"
  );
  if (!result || typeof result.won !== "boolean" || typeof result.draw !== "boolean") {
    throw new TypeError("Rust Caro trả về MoveEvaluation không hợp lệ");
  }

  // The board array belongs to the existing Node/Zalo adapter; rule evaluation stays in Rust.
  board[index] = symbol;
  return { ok: true, cell, index, symbol, won: result.won, draw: result.draw };
}

function chooseAiMove(board, aiSymbol = "O") {
  if (!isValidRustBoard(board) || (aiSymbol !== "X" && aiSymbol !== "O")) return null;
  const result = requireRust(
    nativeCore.tryCaroChooseAiMove(board, aiSymbol),
    "choose_ai_move"
  );
  return result == null ? null : Number(result);
}

module.exports = {
  BOARD_SIZE,
  CELL_COUNT,
  WIN_LENGTH,
  createBoard,
  checkWinner,
  placeMove,
  chooseAiMove,
  getNativeDiagnostics: nativeCore.getGameCoreDiagnostics
};
