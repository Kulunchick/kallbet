// The optional parts of a Prediction on a Match card (spec #77): which choices a
// card offers and how a decided part is marked. Pure, tested by
// scripts/prediction-parts.test.mjs (`npm test`). #79 adds the Exact Score, #82
// the MVP Pick; both reuse `partMark`.

export type Format = "bo1" | "bo3" | "bo5";

/** A series map score in the Match's team order (`MatchScore`). */
export type Score = { team_a: number; team_b: number };

/** How one part of a Prediction scored (`Verdict`). */
export type PartResult = "pending" | "correct" | "wrong" | "missing" | "void";

/** Maps a team must win to take the series; `null` for a Bo1 (no Exact Score). */
export function mapsToWin(format: Format): number | null {
  switch (format) {
    case "bo3":
      return 2;
    case "bo5":
      return 3;
    default:
      return null;
  }
}

/** Every final score won by side `a` or `b` of a series of `format`, closest last. */
export function scoreOptions(format: Format, side: "a" | "b"): Score[] {
  const needed = mapsToWin(format);
  if (needed === null) return [];
  const options: Score[] = [];
  for (let lost = 0; lost < needed; lost++) {
    options.push(side === "a" ? { team_a: needed, team_b: lost } : { team_a: lost, team_b: needed });
  }
  return options;
}

type CardParts = {
  format: Format;
  team_a: { id: number } | null;
  team_b: { id: number } | null;
  my_prediction: number | null;
};

/** The side of the card my picked team is on, if I picked one of its teams. */
export function myPickSide(card: Pick<CardParts, "team_a" | "team_b" | "my_prediction">): "a" | "b" | null {
  if (card.my_prediction === null) return null;
  if (card.team_a?.id === card.my_prediction) return "a";
  if (card.team_b?.id === card.my_prediction) return "b";
  return null;
}

/** The Exact Score buttons of a card: the scores my picked team can win by; none on a Bo1 or before a pick. */
export function scoreChoices(card: CardParts): Score[] {
  const side = myPickSide(card);
  return side === null ? [] : scoreOptions(card.format, side);
}

export function sameScore(a: Score | null | undefined, b: Score | null | undefined): boolean {
  return a != null && b != null && a.team_a === b.team_a && a.team_b === b.team_b;
}

/** The Exact Score after a click on a score button: clicking my current score clears it. */
export function nextScore(current: Score | null, clicked: Score): Score | null {
  return sameScore(current, clicked) ? null : clicked;
}

/** A score as the card prints it, in team order: "2:1". */
export function formatScore(score: Score): string {
  return `${score.team_a}:${score.team_b}`;
}

/** ✓ or ✗ for a decided part; nothing while pending, missing, Void or not offered. */
export function partMark(result: PartResult | null | undefined): "correct" | "wrong" | null {
  return result === "correct" || result === "wrong" ? result : null;
}

/** A player of an announced lineup (HLTV player id). */
export type LineupPlayer = { id: number; nickname: string };

/** The ten players of a Match's announced lineups, per side of the card. */
export type Lineups = { team_a: LineupPlayer[]; team_b: LineupPlayer[] };

/** One team's players in the MVP picker. */
export type MvpGroup = { side: "team_a" | "team_b"; players: LineupPlayer[] };

type CardMvp = {
  team_a: { id: number } | null;
  team_b: { id: number } | null;
  my_prediction: number | null;
  lineups: Lineups | null;
  my_mvp_player_id: number | null;
  my_mvp_left_lineup: boolean;
};

/**
 * What the MVP picker of an open card shows: nothing before a winner pick (the
 * Prediction is written with it), a disabled picker with a note while the
 * lineups are unknown, else the ten players.
 */
export function mvpPicker(card: CardMvp): "hidden" | "unavailable" | "open" {
  if (myPickSide(card) === null) return "hidden";
  return card.lineups === null ? "unavailable" : "open";
}

/** The players to choose from, grouped by team: either team's, whichever I picked to win. */
export function mvpGroups(lineups: Lineups | null): MvpGroup[] {
  if (lineups === null) return [];
  return (["team_a", "team_b"] as const).map((side) => ({ side, players: lineups[side] }));
}

/** The MVP Pick after a click on a player: clicking my current pick clears it. */
export function nextMvp(current: number | null, clicked: number): number | null {
  return current === clicked ? null : clicked;
}

/** The warning of an open card: my MVP Pick is no longer in the announced lineup. */
export function mvpWarning(card: Pick<CardMvp, "my_mvp_player_id" | "my_mvp_left_lineup">): boolean {
  return card.my_mvp_player_id !== null && card.my_mvp_left_lineup;
}
