// Tests of the Match card's optional Prediction parts (run by `npm test`).
import assert from "node:assert/strict";
import test from "node:test";

import {
  formatScore, mapsToWin, myPickSide, nextScore, partMark, sameScore, scoreChoices, scoreOptions,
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
