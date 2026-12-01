import { useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { useParams } from "react-router";

import { Avatar } from "../../components/Avatar";
import { TeamLogo } from "../../components/TeamLogo";
import type { MatchCard as Card, RevealedPrediction, TeamRef } from "./api";
import { cardState, hasPreliminaryPick, pickMark } from "./layout";
import {
  formatScore, mvpGroups, mvpPicker, mvpWarning, nextMvp, nextScore, othersPartsHidden, partMark, partsWindow,
  sameScore, scoreChoices, type PartResult, type Score,
} from "./parts";
import { RationaleList } from "./RationalePanel";
import {
  nextRevealState, REVEAL_CUE_FADE_MS, REVEAL_CUE_MS, revealDelayMs, revealKey, revealTracker,
  type RevealState,
} from "./reveal";
import { formatAgo, formatSpan, formatStart } from "./time";

type Props = {
  card: Card;
  now: number;
  saving: boolean;
  onPredict: (team: TeamRef) => void;
  /** Sets (or, with `null`, clears) my Exact Score for my picked team. */
  onScore: (score: Score | null) => void;
  /** Sets (or, with `null`, clears) my MVP Pick, a player of the announced lineups. */
  onMvp: (player: number | null) => void;
  /** Also show where the data comes from, how fresh it is and League Overrides. */
  showMeta?: boolean;
};

export function MatchCard({ card, now, saving, onPredict, onScore, onMvp, showMeta = false }: Props) {
  const { t, i18n } = useTranslation("matches");
  const language = i18n.resolvedLanguage ?? "en";
  const locksAt = card.lock.locks_at ? Date.parse(card.lock.locks_at) : null;
  const locked = card.lock.locked || (locksAt !== null && locksAt <= now);
  const state = cardState(card);
  const settled = state === "finished" || state === "void";
  const showChoices = state === "upcoming" && card.lock.can_predict && !locked
    && card.team_a !== null && card.team_b !== null;
  const { count, eligible, revealed } = card.predictions;
  const myTeam = [card.team_a, card.team_b].find((team) => team?.id === card.my_prediction);
  const unpicked = showChoices && card.my_prediction === null;
  const showResult = !showChoices && (myTeam !== undefined || card.my_result !== "pending");
  // ADR-0006: after the humans' Lock my Exact Score and MVP Pick stay open
  // until Hard Lock (the winner buttons are locked by then).
  const parts = partsWindow(card, now);
  const partsOpen = showChoices || parts === "after_lock";
  const scores = partsOpen ? scoreChoices(card) : [];
  const mvp = partsOpen ? mvpPicker(card) : "hidden";
  const hardLocksAt = card.lock.hard_locks_at;
  const partsHidden = state === "upcoming" && othersPartsHidden(revealed);

  const { id: league } = useParams();
  const reveal = useRevealState(revealKey(league, card.id), revealed !== null);
  const cue = useRevealCue(reveal === "just-revealed");
  // The last input inside this card: a pick made with the keyboard gets no motion.
  const lastInput = useRef<"pointer" | "keyboard" | null>(null);

  function side(team: TeamRef | null, align: "start" | "end") {
    return (
      <TeamSide
        team={team}
        align={align}
        winner={team !== null && card.winner === team.id}
        loser={team !== null && card.winner !== null && card.winner !== team.id}
        mine={team !== null && card.my_prediction === team.id}
        choice={showChoices}
        saving={saving}
        picks={revealed}
        revealing={reveal === "just-revealed"}
        animateCheck={lastInput.current === "pointer"}
        onPick={onPredict}
      />
    );
  }

  return (
    <article
      className="card flex min-w-0 flex-col gap-3 px-3 py-3.5 sm:px-4"
      aria-busy={saving}
      onPointerDownCapture={() => {
        lastInput.current = "pointer";
        cue.dismiss("pointer");
      }}
      onKeyDownCapture={() => {
        lastInput.current = "keyboard";
        cue.dismiss("keyboard");
      }}
    >
      <span role="status" className="sr-only">
        {cue.state !== "off"
          ? t("revealedFor", { a: card.team_a?.name ?? t("tbd"), b: card.team_b?.name ?? t("tbd") })
          : ""}
      </span>
      <header className="flex flex-wrap items-center justify-between gap-x-3 gap-y-1">
        <LockLine
          card={card}
          locked={locked}
          locksAt={locksAt}
          now={now}
          cue={reveal === "just-revealed" ? cue.state : null}
        />
        <span className="ml-auto text-[13px] text-mute">
          <span className="uppercase">{t(`format.${card.format}`)}</span>
          {" · "}
          {card.scheduled_start ? formatStart(card.scheduled_start, language) : t("startUnknown")}
        </span>
      </header>

      <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-start gap-2">
        {side(card.team_a, "start")}
        {card.score ? (
          <span className="self-start whitespace-nowrap pt-0.5 text-center text-2xl font-extrabold leading-none tabular-nums sm:text-3xl">
            {card.score.team_a}<span className="mx-0.5 font-medium text-mute">:</span>{card.score.team_b}
          </span>
        ) : (
          <span className="self-center text-xs font-bold uppercase text-mute">{t("vs")}</span>
        )}
        {side(card.team_b, "end")}
      </div>

      {scores.length > 0 && (
        <ScorePicker
          choices={scores}
          current={card.my_score}
          saving={saving}
          onPick={(score) => onScore(nextScore(card.my_score, score))}
        />
      )}

      {mvp !== "hidden" && (
        <MvpPicker card={card} unavailable={mvp === "unavailable"} saving={saving} onPick={onMvp} />
      )}

      {!showChoices && parts === "after_lock" && (
        <p className="text-xs text-emerald-b">
          {hardLocksAt
            ? t("parts.openUntil", { time: formatStart(hardLocksAt, language) })
            : t("parts.open")}
        </p>
      )}

      {card.lineups && mvp !== "open" && (
        <section aria-label={t("lineups.title")} className="grid grid-cols-2 gap-3 text-xs">
          {(["team_a", "team_b"] as const).map((side) => (
            <div key={side}>
              <h3 className="mb-1 font-semibold text-mute">
                {t("lineups.team", { team: card[side]?.name })}
              </h3>
              <ul className="flex flex-wrap gap-x-2 gap-y-1">
                {card.lineups?.[side].map((player) => <li key={player.id}>{player.nickname}</li>)}
              </ul>
            </div>
          ))}
        </section>
      )}

      {card.mvp && (
        <section className="grid gap-1 text-xs" aria-label={t("mvp.matchMvp")}>
          <h3 className="font-semibold text-mute">{t("mvp.matchMvp")}</h3>
          <ul className="flex flex-wrap gap-x-3 gap-y-1">
            {card.mvp.map(({ id, nickname, rating }) => (
              <li key={id}>
                {nickname}
                {rating !== null && (
                  <>
                    {" "}
                    <span className="tabular-nums text-mute">
                      {rating.toLocaleString(language, { minimumFractionDigits: 2, maximumFractionDigits: 2 })}
                    </span>
                  </>
                )}
              </li>
            ))}
          </ul>
        </section>
      )}

      <RationaleList card={card} />

      {partsHidden && (
        <p className="text-xs text-mute">
          {hardLocksAt
            ? t("parts.hiddenUntil", { time: formatStart(hardLocksAt, language) })
            : t("parts.hidden")}
        </p>
      )}

      {hasPreliminaryPick(revealed) && (
        <p className="text-xs text-mute">
          <span aria-hidden="true">*{" "}</span>
          {t("bot.preliminaryHint")}
        </p>
      )}

      <footer className="flex flex-wrap items-baseline gap-x-3 gap-y-1 text-[13px]">
        <span className="text-mute">
          {revealed !== null && !settled && <>{t("locked")}{" · "}</>}
          {t("predictedCount", { n: count, m: eligible })}
          {unpicked && <>{" · "}{t("unpickedHint")}</>}
        </span>
        {showResult && (
          <PredictionResult
            result={card.my_result}
            team={myTeam ?? undefined}
            points={card.my_points}
            score={card.my_score}
            scoreResult={card.my_score_result}
            mvp={card.my_mvp_player_id === null ? null : { nickname: card.my_mvp_nickname, result: card.my_mvp_result }}
          />
        )}
        {showMeta && <MetaLine card={card} settled={settled} now={now} language={language} />}
      </footer>
    </article>
  );
}

/**
 * Where this card is in its Reveal: `just-revealed` exactly once, when this
 * page session saw the Predictions hidden and then revealed (see reveal.ts).
 */
function useRevealState(key: string, revealed: boolean): RevealState {
  const mounted = useRef<{ key: string; prev: RevealState | undefined } | null>(null);
  if (mounted.current === null || mounted.current.key !== key) {
    mounted.current = { key, prev: revealTracker.initial(key) };
  }
  const state = nextRevealState(mounted.current.prev, { revealed, played: revealTracker.played(key) });
  useLayoutEffect(() => {
    if (mounted.current?.key === key) mounted.current.prev = state;
    revealTracker.commit(key, state);
  }, [key, state]);
  return state;
}

type CueState = "on" | "leaving" | "off";

/**
 * The "Predictions revealed" cue of a just revealed card, shown in its Lock
 * status slot. It fades out after about 6 s or on the next pointer interaction,
 * and goes at once on a key press (keyboard actions never animate).
 */
function useRevealCue(justRevealed: boolean) {
  const [state, setState] = useState<CueState>("on");
  const shown: CueState = justRevealed ? state : "off";

  useEffect(() => {
    if (!justRevealed) return;
    const timer = window.setTimeout(() => setState((s) => (s === "on" ? "leaving" : s)), REVEAL_CUE_MS);
    return () => window.clearTimeout(timer);
  }, [justRevealed]);

  useEffect(() => {
    if (shown !== "leaving") return;
    const timer = window.setTimeout(() => setState("off"), REVEAL_CUE_FADE_MS);
    return () => window.clearTimeout(timer);
  }, [shown]);

  function dismiss(input: "pointer" | "keyboard") {
    if (shown === "off") return;
    if (input === "keyboard") setState("off");
    else setState((s) => (s === "on" ? "leaving" : s));
  }

  return { state: shown, dismiss };
}

/** Source, freshness and League Overrides: small print, only when asked for. */
function MetaLine({
  card, settled, now, language,
}: {
  card: Card;
  settled: boolean;
  now: number;
  language: string;
}) {
  const { t } = useTranslation("matches");
  const source = card.source === null ? t("addedByHand") : t(`source.${card.source}`);
  const overridden = card.overridden.length > 0
    ? t("overridden", {
      fields: card.overridden.map((field) => t(`overriddenField.${field}`)).join(", "),
    })
    : null;
  return (
    <span className="ml-auto flex flex-wrap items-baseline justify-end gap-x-2 text-right text-xs text-mute">
      <span>
        {settled || card.source === null
          ? source
          : t("freshness", { ago: formatAgo(card.updated_at, now, language), source })}
      </span>
      {overridden && (
        <span className="inline-flex items-center gap-1" title={overridden}>
          <PencilIcon />
          {overridden}
        </span>
      )}
    </span>
  );
}

/**
 * The Exact Score buttons of an open card, for the team I picked: a click sets
 * that score, a click on my score clears it.
 */
function ScorePicker({
  choices, current, saving, onPick,
}: {
  choices: Score[];
  current: Score | null;
  saving: boolean;
  onPick: (score: Score) => void;
}) {
  const { t } = useTranslation("matches");
  return (
    <div role="group" aria-label={t("score.label")} className="flex flex-wrap items-center gap-2 text-[13px]">
      <span className="text-mute">{t("score.label")}</span>
      {choices.map((score) => {
        const mine = sameScore(current, score);
        return (
          <button
            key={formatScore(score)}
            type="button"
            aria-pressed={mine}
            aria-label={t("score.pick", { score: formatScore(score) })}
            disabled={saving}
            onClick={() => onPick(score)}
            className={`tap inline-flex min-w-12 items-center justify-center rounded-lg border px-3 text-sm font-bold tabular-nums active:scale-[.97] motion-reduce:active:scale-100 disabled:cursor-wait disabled:opacity-60 ${mine
              ? "border-emerald-a bg-emerald-a/10 text-emerald-b shadow-[inset_0_0_0_1px_var(--color-emerald-a)]"
              : "border-line bg-raised [@media(hover:hover)_and_(pointer:fine)]:hover:border-emerald-a"}`}
          >
            {formatScore(score)}
          </button>
        );
      })}
    </div>
  );
}

/**
 * The MVP picker of an open card, after a winner pick: the ten players of the
 * announced lineups grouped by team (either team's, whichever I picked to win);
 * a click sets that player, a click on my pick clears it. While the lineups are
 * unknown it is disabled with a note; a pick that left the lineup is kept and
 * warned about.
 */
function MvpPicker({
  card, unavailable, saving, onPick,
}: {
  card: Card;
  unavailable: boolean;
  saving: boolean;
  onPick: (player: number | null) => void;
}) {
  const { t } = useTranslation("matches");
  const warned = mvpWarning(card);
  return (
    <section aria-label={t("mvp.label")} className="grid gap-2 text-[13px]">
      <h3 className="font-semibold text-mute">{t("mvp.label")}</h3>
      {unavailable ? (
        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            disabled
            aria-describedby={`mvp-note-${card.id}`}
            className="tap inline-flex items-center rounded-lg border border-line bg-raised px-3 text-sm font-semibold opacity-60"
          >
            {t("mvp.disabled")}
          </button>
          <span id={`mvp-note-${card.id}`} className="text-mute">{t("mvp.unavailable")}</span>
        </div>
      ) : (
        <div className="grid grid-cols-2 gap-3">
          {mvpGroups(card.lineups).map(({ side, players }) => (
            <div key={side} role="group" aria-label={t("lineups.team", { team: card[side]?.name })}>
              <div className="mb-1 text-xs font-semibold text-mute">{card[side]?.name}</div>
              <ul className="flex flex-wrap gap-1.5">
                {players.map((player) => {
                  const mine = card.my_mvp_player_id === player.id;
                  return (
                    <li key={player.id}>
                      <button
                        type="button"
                        aria-pressed={mine}
                        aria-label={t("mvp.pick", { player: player.nickname })}
                        disabled={saving}
                        onClick={() => onPick(nextMvp(card.my_mvp_player_id, player.id))}
                        className={`tap inline-flex items-center justify-center rounded-lg border px-2.5 text-sm font-semibold active:scale-[.97] motion-reduce:active:scale-100 disabled:cursor-wait disabled:opacity-60 ${mine
                          ? "border-emerald-a bg-emerald-a/10 text-emerald-b shadow-[inset_0_0_0_1px_var(--color-emerald-a)]"
                          : "border-line bg-raised [@media(hover:hover)_and_(pointer:fine)]:hover:border-emerald-a"}`}
                      >
                        {player.nickname}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </div>
      )}
      {warned && (
        <p role="status" className="rounded-lg border border-danger/40 bg-danger/10 px-3 py-2 text-danger">
          <span aria-hidden="true">⚠ </span>
          {t("mvp.left", { player: card.my_mvp_nickname ?? "" })}
        </p>
      )}
    </section>
  );
}

/** A Prediction's MVP Pick, with a check or a cross once it is decided. */
function MvpTag({ nickname, result }: { nickname: string | null; result: PartResult | null }) {
  const { t } = useTranslation("matches");
  const mark = partMark(result);
  const tone = mark === "correct" ? "text-emerald-b" : mark === "wrong" ? "text-danger" : "text-mute";
  const player = nickname ?? "?";
  const label = mark ? t(`mvp.${mark}`, { player }) : t("mvp.of", { player });
  return (
    <span className={`font-semibold ${tone}`} title={label}>
      <span aria-hidden="true">
        {t("mvp.short", { player })}
        {mark && <>{" "}{mark === "correct" ? "✓" : "✕"}</>}
      </span>
      <span className="sr-only">{label}</span>
    </span>
  );
}

/** A Prediction's Exact Score, with a check or a cross once it is decided. */
function ScoreTag({ score, result }: { score: Score; result: PartResult | null }) {
  const { t } = useTranslation("matches");
  const mark = partMark(result);
  const tone = mark === "correct" ? "text-emerald-b" : mark === "wrong" ? "text-danger" : "text-mute";
  const label = mark ? t(`score.${mark}`, { score: formatScore(score) }) : t("score.of", { score: formatScore(score) });
  return (
    <span className={`font-semibold tabular-nums ${tone}`} title={label}>
      <span aria-hidden="true">
        {formatScore(score)}
        {mark && <>{" "}{mark === "correct" ? "✓" : "✕"}</>}
      </span>
      <span className="sr-only">{label}</span>
    </span>
  );
}

function PredictionResult({
  result, team, points, score, scoreResult, mvp,
}: {
  result: Card["my_result"];
  team?: TeamRef;
  points: number;
  score: Score | null;
  scoreResult: PartResult | null;
  mvp: { nickname: string | null; result: PartResult } | null;
}) {
  const { t } = useTranslation("matches");
  const correct = result === "correct";
  const wrong = result === "wrong";
  const myScore = (score || mvp) && (
    <>
      {score && (
        <>
          <span aria-hidden="true">{" · "}</span>
          <span className="sr-only">{" "}</span>
          <ScoreTag score={score} result={scoreResult} />
        </>
      )}
      {mvp && (
        <>
          <span aria-hidden="true">{" · "}</span>
          <span className="sr-only">{" "}</span>
          <MvpTag nickname={mvp.nickname} result={mvp.result} />
        </>
      )}
    </>
  );
  if (correct || wrong) {
    return (
      <span className={`font-semibold ${correct ? "text-emerald-b" : "text-danger"}`}>
        <span aria-hidden="true">{correct ? "✓" : "✕"}{" "}{t(`resultShort.${result}`)}</span>
        <span className="sr-only">{t(`result.${result}`)}.</span>
        {team && (
          <>
            <span aria-hidden="true">{" · "}</span>
            <span className="sr-only">{" "}</span>
            {t("youPicked", { team: team.name })}
          </>
        )}
        {myScore}
        {points > 0 && (
          <>
            <span aria-hidden="true">{" · "}</span>
            <span className="font-bold text-gold-a">{t("pointsEarned", { count: points })}</span>
          </>
        )}
      </span>
    );
  }
  return (
    <span className="text-mute">
      {team ? t("youPicked", { team: team.name }) : result !== "pending" && t(`result.${result}`)}
      {myScore}
    </span>
  );
}

function TeamSide({
  team, align, winner, loser, mine, choice, saving, picks, revealing, animateCheck, onPick,
}: {
  team: TeamRef | null;
  align: "start" | "end";
  winner: boolean;
  loser: boolean;
  mine: boolean;
  choice: boolean;
  saving: boolean;
  picks: RevealedPrediction[] | null;
  /** Play the Reveal: the picks fade up in a stagger. */
  revealing: boolean;
  /** A check that appears now (a pick made with a pointer) scales in. */
  animateCheck: boolean;
  onPick: (team: TeamRef) => void;
}) {
  const { t } = useTranslation("matches");
  const end = align === "end";
  const logo = team && <TeamLogo id={team.id} className="size-5 shrink-0" />;
  const name = <span className="min-w-0 break-words" title={team?.name}>{team?.name ?? t("tbd")}</span>;
  if (choice && team) {
    return (
      <button
        type="button"
        aria-pressed={mine}
        aria-label={`${t("pick")}: ${team.name}`}
        disabled={saving}
        onClick={() => onPick(team)}
        className={`pick-choice flex min-h-12 min-w-0 items-center justify-center gap-2 rounded-lg border px-2 py-2 text-base font-bold active:scale-[.97] motion-reduce:active:scale-100 disabled:cursor-wait disabled:opacity-60 ${mine
          ? "border-emerald-a bg-emerald-a/10 text-emerald-b shadow-[inset_0_0_0_1px_var(--color-emerald-a)]"
          : "border-line bg-raised [@media(hover:hover)_and_(pointer:fine)]:hover:border-emerald-a"}`}
      >
        {logo}
        {name}
        {mine && <CheckIcon className={`size-4 shrink-0 ${animateCheck ? "pick-check-enter" : ""}`} />}
      </button>
    );
  }

  const teamPicks = picks?.filter((pick) => team && pick.team_id === team.id) ?? [];
  const tone = winner ? "font-bold text-fg" : loser ? "font-semibold text-mute" : team ? "font-semibold text-fg" : "text-mute";
  return (
    <div className={`flex min-w-0 flex-col gap-1.5 ${end ? "items-end text-right" : "items-start"}`}>
      <div className={`flex min-w-0 max-w-full items-center gap-1.5 text-base ${end ? "flex-row-reverse" : ""} ${tone}`}>
        {logo}
        {name}
      </div>
      {winner && (
        <span className="inline-flex items-center gap-1 rounded-full bg-emerald-a/10 px-2 py-0.5 text-xs font-semibold text-emerald-b">
          <CheckIcon className="size-3 shrink-0" />
          {t("winner")}
        </span>
      )}
      {picks !== null && team && (
        <ul
          aria-label={t("pickedBy", { team: team.name })}
          className={`flex min-h-6 flex-wrap gap-1 ${end ? "justify-end" : ""} ${revealing ? "reveal-enter" : ""}`}
        >
          {teamPicks.map((pick, index) => (
            <RevealedPick key={pick.user_id} pick={pick} delayMs={revealing ? revealDelayMs(index) : null} />
          ))}
        </ul>
      )}
    </div>
  );
}

/** One revealed Prediction: the Member's avatar; a Bot User's also carries a bot badge. */
function RevealedPick({ pick, delayMs }: { pick: RevealedPrediction; delayMs: number | null }) {
  const { t } = useTranslation("matches");
  const mark = pickMark(pick);
  const style = delayMs === null ? undefined : ({ "--reveal-delay": `${delayMs}ms` } as CSSProperties);
  const score = (pick.score || pick.mvp_player_id !== null) && (
    <span className="flex flex-wrap items-center gap-x-1.5 pr-1.5 text-xs">
      {pick.score && <ScoreTag score={pick.score} result={pick.score_result} />}
      {pick.mvp_player_id !== null && <MvpTag nickname={pick.mvp_nickname} result={pick.mvp_result} />}
    </span>
  );
  if (mark === "human") {
    return (
      <li
        title={pick.nickname}
        style={style}
        className={score ? "flex items-center gap-1 rounded-full border border-line bg-raised" : undefined}
      >
        <Avatar url={pick.avatar_url} nickname={pick.nickname} className="size-6" />
        <span className="sr-only">{pick.nickname}</span>
        {score}
      </li>
    );
  }
  const preliminary = mark === "bot_preliminary";
  const label = t(preliminary ? "bot.preliminaryPrediction" : "bot.pick", { nickname: pick.nickname });
  return (
    <li
      title={label}
      style={style}
      className={`flex items-center gap-1 rounded-full border border-line bg-raised pr-1.5 ${preliminary ? "border-dashed" : ""}`}
    >
      <Avatar url={pick.avatar_url} nickname={pick.nickname} className="size-6" />
      <span aria-hidden="true" className="text-xs font-bold uppercase leading-none text-mute">
        {t("bot.badge")}{preliminary && "*"}
      </span>
      <span className="sr-only">{label}</span>
      {score}
    </li>
  );
}

/**
 * The Lock status, the most important fact on the card. On a card just
 * revealed (`cue` set) the status and the "Predictions revealed" cue share one
 * grid cell and crossfade (opacity only), so the slot keeps its size and
 * nothing below moves when the cue leaves.
 */
function LockLine({
  card, locked, locksAt, now, cue,
}: {
  card: Card;
  locked: boolean;
  locksAt: number | null;
  now: number;
  cue: CueState | null;
}) {
  const { t } = useTranslation("matches");
  const state = cardState(card);
  let content: ReactNode;
  let tone = "font-semibold";
  if (state === "live") {
    tone = "font-bold uppercase text-danger";
    content = <><span aria-hidden="true" className="size-2 shrink-0 rounded-full bg-danger" />{t("status.live")}</>;
  } else if (state === "void") {
    tone = "font-semibold text-mute";
    content = (
      <span title={t(card.status === "cancelled" ? "void.cancelled" : "void.noWinner")}>{t("void.badge")}</span>
    );
  } else if (state === "finished") {
    tone = "font-semibold text-mute";
    content = t("status.finished");
  } else if (locked) {
    tone = "font-semibold text-fg";
    content = <><LockIcon />{t("locked")}</>;
  } else if (locksAt === null) {
    tone = "font-semibold text-mute";
    content = t("lockUnknown");
  } else {
    tone = "font-semibold text-emerald-b";
    const key = card.lock.edit_window && card.lock.can_predict ? "editWindow" : "locksIn";
    content = <><ClockIcon />{t(key, { time: formatSpan(t, locksAt - now) })}</>;
  }
  const status = <span className={`inline-flex min-w-0 items-center gap-1.5 text-base ${tone}`}>{content}</span>;
  if (cue === null) return status;
  return (
    <span className="lock-cue inline-grid min-w-0" data-cue={cue}>
      <span className="lock-cue-status inline-flex min-w-0">{status}</span>
      <span
        aria-hidden="true"
        className="lock-cue-label inline-flex min-w-0 items-center gap-1.5 text-base font-semibold text-emerald-b"
      >
        <CheckIcon className="size-4 shrink-0" />
        {t("revealed")}
      </span>
    </span>
  );
}

const iconProps = {
  "aria-hidden": true,
  viewBox: "0 0 24 24",
  fill: "none",
  stroke: "currentColor",
  strokeWidth: 2,
  strokeLinecap: "round",
  strokeLinejoin: "round",
} as const;

function ClockIcon() {
  return (
    <svg {...iconProps} className="size-4 shrink-0">
      <circle cx="12" cy="12" r="9" />
      <path d="M12 7v5l3 2" />
    </svg>
  );
}

function LockIcon() {
  return (
    <svg {...iconProps} className="size-4 shrink-0">
      <rect x="5" y="11" width="14" height="10" rx="2" />
      <path d="M8 11V7a4 4 0 0 1 8 0v4" />
    </svg>
  );
}

function CheckIcon({ className }: { className: string }) {
  return (
    <svg {...iconProps} strokeWidth={2.5} className={className}>
      <path d="M5 12.5l4.5 4.5L19 7.5" />
    </svg>
  );
}

function PencilIcon() {
  return (
    <svg {...iconProps} className="size-3 shrink-0">
      <path d="M4 20h4L19 9l-4-4L4 16v4z" />
    </svg>
  );
}
