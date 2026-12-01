import { api } from "../../api/client";
import type { EventInfo } from "../leagues/api";
import type { Lineups, PartResult, Score } from "./parts";
import type { Rationale } from "./rationale";

export type DataSource = "hltv" | "pandascore" | "liquipedia";
export type MatchStatus = "upcoming" | "live" | "finished" | "cancelled";
export type StageKind = "swiss" | "playoffs" | "groups";

export type TeamRef = { id: number; name: string };

export type RevealedPrediction = {
  user_id: number;
  nickname: string;
  avatar_url: string | null;
  team_id: number;
  /** The Prediction of a Bot User. */
  is_bot: boolean;
  /** A Bot User's Prediction before Hard Lock: it may still change. */
  preliminary: boolean;
  /** The Prediction's Rationale, if it has one (#23); without `p_score`/`mvp_form` while `parts_hidden`. */
  rationale: Rationale | null;
  /**
   * Another Member's Exact Score and MVP Pick before Hard Lock (ADR-0006): they
   * may still change, so the parts and their results are `null`. Never on my own.
   */
  parts_hidden: boolean;
  /** The Exact Score (#79), in the card's team order. */
  score: Score | null;
  /** How the Exact Score scored; `null` on a Match that offers none (a Bo1). */
  score_result: PartResult | null;
  /** The MVP Pick (#82), an HLTV player id, and the player's nickname. */
  mvp_player_id: number | null;
  mvp_nickname: string | null;
  /** How the MVP Pick scored (`pending` until the Match MVP is known); `null` while `parts_hidden`. */
  mvp_result: PartResult | null;
};

/** "N of M predicted"; `revealed` stays null until Reveal (`PredictionsView`). */
export type Predictions = {
  count: number;
  eligible: number;
  revealed_at: string | null;
  revealed: RevealedPrediction[] | null;
};

/** One Match as the signed-in Member sees it (`MatchCard` in src/api/matches.rs). */
export type MatchCard = {
  id: number;
  team_a: TeamRef | null;
  team_b: TeamRef | null;
  /** The announced lineups of the Match's teams (#81); `null` until known. */
  lineups: Lineups | null;
  mvp: { id: number; nickname: string; rating: number | null }[] | null;
  format: "bo1" | "bo3" | "bo5";
  /** Slot within its Playoffs round (`null` outside the Playoffs). */
  bracket_slot: number | null;
  scheduled_start: string | null;
  actual_start: string | null;
  status: MatchStatus;
  winner: number | null;
  score: { team_a: number; team_b: number } | null;
  lock: {
    locks_at: string | null;
    locked_at: string | null;
    locked: boolean;
    edit_window: boolean;
    can_predict: boolean;
    /** The Hard Lock: until then my Exact Score and MVP Pick stay editable (ADR-0006). */
    hard_locks_at: string | null;
    /** I can set, change or clear my Exact Score and MVP Pick now (`partsWindow`). */
    can_edit_parts: boolean;
  };
  my_prediction: number | null;
  /** My Exact Score (#79), in the card's team order. */
  my_score: Score | null;
  /** My MVP Pick (#82): kept even after the player left the announced lineup. */
  my_mvp_player_id: number | null;
  my_mvp_nickname: string | null;
  /** My MVP Pick is no longer in the announced lineup: the card warns, I can re-pick. */
  my_mvp_left_lineup: boolean;
  predictions: Predictions;
  /** How my winner pick scored. */
  my_result: PartResult;
  /** How my Exact Score scored; `null` on a Match that offers none (a Bo1). */
  my_score_result: PartResult | null;
  /** How my MVP Pick scored. */
  my_mvp_result: PartResult;
  /** One Point per correct part, times the Stage's Points multiplier. */
  my_points: number;
  /** `null` for a Match a League Admin added by hand. */
  source: DataSource | null;
  updated_at: string;
  /** League Overrides in force on this Match (#13). */
  overridden: ("scheduled_start" | "result" | "teams")[];
  added_by_hand: boolean;
};

export type MatchGroup =
  | { kind: "record"; wins: number; losses: number; matches: MatchCard[] }
  | { kind: "playoff_round"; rounds_before_final: number; matches: MatchCard[] }
  | { kind: "unplaced"; matches: MatchCard[] };

export type StageView = {
  ordinal: number;
  kind: StageKind;
  name: string;
  groups: MatchGroup[];
};

export type MatchesView = { event: EventInfo; stages: StageView[] };

export type Prediction = {
  match_id: number;
  team_id: number;
  score: Score | null;
  mvp_player_id: number | null;
  updated_at: string;
};

/** The optional parts of a Prediction, as the card holds them. */
export type PredictionParts = { score: Score | null; mvp_player_id: number | null };

export const getMatches = (league: number) => api<MatchesView>(`/leagues/${league}/matches`);
/**
 * Replaces my Prediction as a whole: a part left out (`null`) is cleared, so a
 * new winner pick clears the Exact Score; send the MVP Pick again to keep it.
 * `quiet`: the page shows its own confirmation and its own inline error instead
 * of the shared notices, so each outcome is announced once.
 */
export const predict = (
  league: number,
  match: number,
  team_id: number,
  quiet = false,
  parts: PredictionParts = { score: null, mvp_player_id: null },
) =>
  api<Prediction>(`/leagues/${league}/matches/${match}/prediction`, {
    method: "PUT",
    success: "predictionSaved",
    quiet,
    body: { team_id, score: parts.score, mvp_player_id: parts.mvp_player_id },
  });
