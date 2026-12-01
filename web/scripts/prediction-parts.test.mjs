// Tests of the Match card's optional Prediction parts (run by `npm test`).
import assert from "node:assert/strict";
import test from "node:test";

import {
  formatScore, mapsToWin, mvpGroups, mvpPicker, mvpWarning, myPickSide, nextMvp, nextScore, othersPartsHidden,
  partMark, partsWindow, sameScore, scoreChoices, scoreOptions,
} from "../src/pages/matches/parts.ts";

const s = (team_a, team_b) => ({ team_a, team_b });
const card = (format, my_prediction) => ({
  format, team_a: { id: 1 }, team_b: { id: 2 }, my_prediction,
});

test("a Bo3 offers 2-0 and 2-1, a Bo5 3-0, 3-1 and 3-2, a Bo1 nothing", () => {
  assert.deepEqual(scoreOptions("bo3", "a"), [s(2, 0), s(2, 1)]);
  assert.deepEqual(scoreOptions("bo5", "a"), [s(3, 0), s(3, 1), s(3, 2)]);
  assert.deepEqual(scoreOptions("bo1", "a"), []);
  assert.equal(mapsToWin("bo1"), null);
});

test("the scores are in favour of the side picked, in the card's team order", () => {
  assert.deepEqual(scoreOptions("bo3", "b"), [s(0, 2), s(1, 2)]);
  assert.deepEqual(scoreChoices(card("bo3", 2)), [s(0, 2), s(1, 2)]);
  assert.deepEqual(scoreChoices(card("bo5", 1)), [s(3, 0), s(3, 1), s(3, 2)]);
});

test("no score buttons before a winner pick, on a Bo1, or for a team that no longer plays", () => {
  assert.deepEqual(scoreChoices(card("bo3", null)), []);
  assert.deepEqual(scoreChoices(card("bo1", 1)), []);
  assert.deepEqual(scoreChoices(card("bo3", 99)), []);
  assert.equal(myPickSide(card("bo3", 99)), null);
  assert.deepEqual(scoreChoices({ format: "bo3", team_a: null, team_b: { id: 2 }, my_prediction: 2 }), [s(0, 2), s(1, 2)]);
});

test("clicking my score clears it, clicking another sets it", () => {
  assert.equal(nextScore(s(2, 1), s(2, 1)), null);
  assert.deepEqual(nextScore(s(2, 1), s(2, 0)), s(2, 0));
  assert.deepEqual(nextScore(null, s(2, 0)), s(2, 0));
  assert.equal(sameScore(null, s(2, 0)), false);
  assert.equal(sameScore(undefined, undefined), false);
});

test("a part is marked only once decided", () => {
  assert.equal(partMark("correct"), "correct");
  assert.equal(partMark("wrong"), "wrong");
  for (const result of ["pending", "missing", "void", null, undefined]) {
    assert.equal(partMark(result), null, String(result));
  }
});

test("a score prints in team order", () => {
  assert.equal(formatScore(s(1, 2)), "1:2");
});

const lineups = {
  team_a: [{ id: 10, nickname: "a1" }, { id: 11, nickname: "a2" }],
  team_b: [{ id: 20, nickname: "b1" }, { id: 21, nickname: "b2" }],
};
const mvpCard = (my_prediction, lineupsOrNull = lineups) => ({
  team_a: { id: 1 }, team_b: { id: 2 }, my_prediction, lineups: lineupsOrNull,
  my_mvp_player_id: null, my_mvp_left_lineup: false,
});

test("the MVP picker waits for a winner pick and for the lineups", () => {
  assert.equal(mvpPicker(mvpCard(null)), "hidden");
  assert.equal(mvpPicker(mvpCard(99)), "hidden");
  assert.equal(mvpPicker(mvpCard(1, null)), "unavailable");
  assert.equal(mvpPicker(mvpCard(1)), "open");
  // Whichever team I picked to win, the players of both are offered.
  assert.equal(mvpPicker(mvpCard(2)), "open");
});

test("the MVP choices are grouped by team, in the card's team order", () => {
  assert.deepEqual(mvpGroups(lineups), [
    { side: "team_a", players: lineups.team_a },
    { side: "team_b", players: lineups.team_b },
  ]);
  assert.deepEqual(mvpGroups(null), []);
});

test("clicking my MVP Pick clears it, clicking another sets it", () => {
  assert.equal(nextMvp(10, 10), null);
  assert.equal(nextMvp(10, 20), 20);
  assert.equal(nextMvp(null, 20), 20);
});

test("the warning shows only for a pick that left the lineup", () => {
  assert.equal(mvpWarning({ my_mvp_player_id: 10, my_mvp_left_lineup: true }), true);
  assert.equal(mvpWarning({ my_mvp_player_id: 10, my_mvp_left_lineup: false }), false);
  assert.equal(mvpWarning({ my_mvp_player_id: null, my_mvp_left_lineup: true }), false);
});

// --- ADR-0006: the parts stay open, and hidden, until Hard Lock -----------------------

const NOW = Date.parse("2026-12-02T10:00:00Z");
const at = (minutes) => new Date(NOW + minutes * 60_000).toISOString();
const windowCard = (over = {}) => ({
  status: "upcoming",
  team_a: { id: 1 },
  team_b: { id: 2 },
  my_prediction: 1,
  ...over,
  lock: {
    locked: false,
    locks_at: at(120),
    can_predict: true,
    hard_locks_at: at(120),
    can_edit_parts: true,
    ...over.lock,
  },
});
const afterReveal = { locked: true, locks_at: at(-60), can_predict: false, can_edit_parts: true };

test("before the humans' Lock the parts go with the winner buttons", () => {
  assert.equal(partsWindow(windowCard(), NOW), "with_winner");
  assert.equal(partsWindow(windowCard({ my_prediction: null }), NOW), "with_winner");
});

test("after an early Reveal a Member with a winner pick keeps the parts until Hard Lock", () => {
  assert.equal(partsWindow(windowCard({ lock: afterReveal }), NOW), "after_lock");
  // The server has not stamped the end of the final edit window yet.
  assert.equal(partsWindow(windowCard({ lock: { locks_at: at(-1) } }), NOW), "after_lock");
});

test("no parts without a winner pick, at Hard Lock, or once the Match is not upcoming", () => {
  assert.equal(partsWindow(windowCard({ my_prediction: null, lock: afterReveal }), NOW), "closed");
  assert.equal(
    partsWindow(windowCard({ lock: { ...afterReveal, can_edit_parts: false } }), NOW),
    "closed",
    "the server says no (e.g. a Member who joined after the Reveal)",
  );
  assert.equal(partsWindow(windowCard({ lock: { ...afterReveal, hard_locks_at: at(0) } }), NOW), "closed");
  assert.equal(partsWindow(windowCard({ status: "live", lock: afterReveal }), NOW), "closed");
  assert.equal(partsWindow(windowCard({ team_b: null }), NOW), "closed");
});

test("a card says others' parts are hidden only while one of the revealed picks hides them", () => {
  assert.equal(othersPartsHidden(null), false);
  assert.equal(othersPartsHidden([{ parts_hidden: false }]), false);
  assert.equal(othersPartsHidden([{ parts_hidden: false }, { parts_hidden: true }]), true);
});
