# KallBet

A private prediction game for groups of friends: Members pick the winners of CS2 Matches at a pro Event and compete on a Leaderboard. No money is involved.

## Language

### People and groups

**User**:
A person signed in to KallBet (via Telegram), or a Bot User, identified by a site-wide unique Nickname.
_Avoid_: Account, player (a "player" is a CS2 pro)

**Bot User**:
An automated User, authenticated by a bot Bearer token rather than Telegram. It does not hold up the humans' early Reveal, may change its Predictions until Hard Lock, and is shown no revealed Prediction before Hard Lock. A Stage's Pick'em treats it the same way: it does not hold up the humans' early Lock, may replace its Pick'em until the Stage's Hard Lock, and is shown no other Member's Pick'em before it.
_Avoid_: AI player, robot; "bot" alone where the Telegram bot could be meant

**Nickname**:
A User's site-wide unique display name, chosen on the site and changeable at any time.
_Avoid_: Username, login

**League**:
A private group of Users competing on the Predictions for exactly one Event, joined via an Invite Link.
_Avoid_: Room, group, lobby

**Member**:
A User who belongs to a League. A User who leaves or is kicked stops being a Member.
_Avoid_: Participant, player

**League Admin**:
A Member allowed to manage the League: the creator plus any co-admins they appoint.
_Avoid_: Owner, moderator

**Invite Link**:
The secret link that lets a User join a League; a League Admin can reissue it, invalidating the old one.

### Tournament data

**Event**:
A pro CS2 tournament as listed on HLTV (e.g. a Major), identified by its HLTV event id.
_Avoid_: Tournament, cup

**Stage**:
A phase of an Event: a Swiss Stage, a Group Stage or the Playoffs.

**Group Stage**:
Any Stage of a non-Swiss Event that precedes the Playoffs (round-robin or double-elimination groups). Its Matches take Predictions, but it has no Pick'em.

**Swiss Stage**:
A Stage where teams with equal records are paired each round until each has 3 wins (advances) or 3 losses (eliminated).
_Avoid_: Group stage (that is a different Stage kind)

**Playoffs**:
The single-elimination bracket that follows the last Swiss Stage (or Group Stage) of an Event.

**Match**:
A series between two teams within an Event (Bo1, Bo3 or Bo5).
_Avoid_: Game, map (a Map is one game within a Match)

**Scheduled Start**:
The latest known start time of a Match according to the Data Sources; it can move until the Match begins.

**Void Match**:
A Match that counts for nothing: cancelled, or reported without a winner.

### Predicting

**Prediction**:
A Member's choice of the winning team for one Match (the winner pick), with an optional Exact Score and an optional MVP Pick. Only the winner pick is required. The winner pick Locks and is revealed at the Lock; the optional parts stay open, and hidden from the other Members, until the Hard Lock.
_Avoid_: Bet, stake, wager

**Exact Score**:
An optional part of a Prediction: the series map score of a Bo3 or Bo5 Match in favour of the team the Member picked to win (2-0 or 2-1 in a Bo3; 3-0, 3-1 or 3-2 in a Bo5). A Bo1 has none. A correct one earns the League's Exact Score Points (default 1); it is Void when the Match is Void, or when no map score is known 24 hours after the Match finished. A Member with a winner pick may set, change or clear it until the Hard Lock, even after the Lock, without changing the winner pick; other Members see it only from the Hard Lock on.
_Avoid_: Correct score, scoreline (in names, the API and the UI)

**MVP Pick**:
An optional part of a Prediction: one of the ten players of the Match's announced lineups, from either team, chosen as the Match MVP. It cannot be made while the lineups are unknown, nor on a Match HLTV does not know (a local id, or one added by hand). If the picked player later leaves the announced lineup the pick is kept and the Match card warns, so the Member can pick someone else while the Match is open. Like the Exact Score it stays open until the Hard Lock for a Member with a winner pick, is shown to other Members only from the Hard Lock on, and never holds up the early Reveal.
_Avoid_: Player bet, MVP bet (in names, the API and the UI)

**Match MVP**

Every player who played at least one map and shares the highest HLTV Rating over the whole series, at the precision HLTV shows.

**Rationale**:
An optional structured explanation attached to a Prediction, in practice by a Bot User: the estimated win probability of the picked team, a short summary in one or more interface languages, verified adjustment factors with evidence links, and whether the pick goes against the market favourite. It is replaced with the Prediction and shown only with it, so it is hidden until Reveal (from a Bot User, until Hard Lock); its numbers about the optional parts (the Exact Score's probability, the MVP's form) are hidden until Hard Lock.
_Avoid_: Explanation, reasoning, analysis (in names and the API; the SPA's text may say "AI reasoning")

**Lock**:
The moment after which no Prediction for a Match can be made and no winner pick changed: Scheduled Start minus 15 minutes (once both teams are known), actual start, or Reveal, whichever comes first. The Exact Score and MVP Pick of an existing Prediction stay open until the Hard Lock. Once every Eligible Member has predicted (or the Match starts or cancels), a Lock is never undone; if an `Upcoming` Match is postponed while someone Eligible has not yet predicted, it reopens until the new deadline. A Bot User is bound by the Hard Lock only.
_Avoid_: Deadline, close

**Hard Lock**:
The Lock that does not come from an early Reveal: Scheduled Start minus 15 minutes, actual Match start, or cancellation, whichever comes first. After it neither human Members nor Bot Users can make or change Predictions or any of their parts, and every part of everyone's Predictions is shown. A Stage's Pick'em has one too: the Stage's first Match starting, with no 15-minute lead.
_Avoid_: Final lock, bot deadline

**Reveal**:
The moment Members can see each other's winner picks for a Match: when every human Eligible Member has predicted, or at Lock. A Reveal also Locks the Match for the human Members. Other Members' Exact Scores and MVP Picks are shown only from the Hard Lock on.

**Eligible Member**:
A Member whose Prediction counts for a Match: one who joined the League before that Match's Lock (for a Bot User, its Hard Lock) and is still a Member. An early Reveal waits for the human ones only.

**Pick'em**:
A separate per-Stage forecast: for a Swiss Stage, two teams to go 3-0, two to go 0-3 and six others to advance; for the Playoffs, the winner of every bracket slot. It Locks when the Stage's first Match starts (its Hard Lock), or earlier for the human Members once every one of them has submitted; from their Lock on they see each other's. A Bot User is bound by the Hard Lock only.
_Avoid_: Bracket challenge

**Pick**:
A single forecast within a Pick'em (e.g. "Team X goes 3-0").

### Scoring

**Point**:
One unit of score. A correct winner pick earns the Stage's Points (default 1); a correct Exact Score earns the League's Exact Score Points and a correct MVP Pick the League's MVP Pick Points (each 0 to 10, default 1, never multiplied by the Stage's Points; ADR-0007); a correct Pick earns one. Match Points and Pick'em Points are tallied separately.

**Leaderboard**:
The ranking of a League's Members by Match Points, with Playoff Points shown alongside; equal Points share a place.
_Avoid_: Rating, standings

**Playoff Points**:
The Match Points a Member earned on Playoffs Matches.

**Pick'em Leaderboard**:
The separate ranking of a League's Members by Pick'em Points.

### Data

**Data Source**:
An external provider of Event and Match data: HLTV (primary), PandaScore, Liquipedia.
_Avoid_: Provider, feed, API

**Override**:
A manual correction by a League Admin to a Match's time, result (with its map score), teams or visibility, which takes precedence over every Data Source. An Override applies only within its own League.

### Research

**Signal Lab**:
The sidecar's evaluation of Candidate Signals over completed Matches under one fixed protocol (walk-forward by Event, log-loss against the anchor, an Event-level bootstrap and a written verdict rule; since `signal-lab/3` a signal is promoted only if it also picks no fewer winners: its accuracy interval may not lie wholly below zero), with no network. Only its LLM track calls an LLM provider, and only under a Run Budget; a rerun from recorded answers calls none.
_Avoid_: Experiment, A/B test

**Candidate Signal**:
A named criterion the Signal Lab evaluates: a point-in-time estimate of a Match from data observed before its cutoff and parameters fitted on earlier Events. It reaches a live bot only if its verdict is `promote` and the operator selects it.
_Avoid_: Feature (alone), factor (a Rationale's factor is something else)

**Combiner**:
The Signal Lab's regularised logistic model over the logits of the market line and the Valve rating plus the features of Candidate Signals, fitted walk-forward and pulled towards the anchor's weights (so with no training Match it is the anchor).

**Holdout**:
The Matches no fitting and no selection step of the Signal Lab may read: PGL Major Singapore 2026 Stage 2, Stage 3 and Playoffs, and every Event completed after spec #33 was published. The combination frozen by forward selection is evaluated on it once, last; until a Holdout Match is played the report says the Holdout is pending.
_Avoid_: Test set, validation set

**Anchor**:
The reference estimate every research result is measured against: the de-vigged market line and the Valve rating blended 0.8 / 0.2 in logit (either alone when the other is missing; `debate::base`). It picks winners as well as anything measured, but its probabilities are over-confident.
_Avoid_: Baseline (alone), consensus

**Forecaster**:
A trained model that gives a calibrated P(team A wins) for any two teams, a format and a cutoff: `lgbm-ext`, `logreg-ext` or their `ensemble`. A bot uses one only when the operator selects the `Forecaster` policy; without inputs or a valid model it falls back to the Anchor and says why.
_Avoid_: Predictor, AI (the Oracle is the LLM debate)

**Catch-up**:
A bot's per-League choice to take the underdog when that raises its chance of finishing first, decided by backward induction (the DP) on the published Leaderboard, the Matches left and a calibrated probability. It refuses the raw Anchor.
_Avoid_: Tilt, gamble mode

**Feature Store**:
The sidecar's append-only record of what was known when: finished Matches, HLTV match records and pages, ranking weeks, Valve standings and market quotes, each with when it was fetched and when it finished. A Forecaster reads only rows finished before the Match's cutoff.

**Stop Rule**:
The first HTTP 403, 429 or Cloudflare challenge from HLTV stops every HLTV request, survives restarts and stays until the operator clears it: no retry, no evasion.

**Operator**:
The person who runs the KallBet server and sidecar: picks bot policies, clears a Stop Rule, reads the monitoring page (the Users listed in `KALLBET_OPERATOR_USER_IDS`).
_Avoid_: Admin (a League Admin manages one League)

**Run Budget**:
The number of CLI runs per subscription that a Signal Lab run may spend, given by the operator; without one the lab calls no provider. A subscription whose budget is spent is not called again in that run.
_Avoid_: Quota (that is the subscription's own limit)

**Seating**:
Which subscription sits as Market Advocate, Devil's Advocate and Chief Arbiter in the debate. The Signal Lab compares seatings on the Matches with a roster flag (a pre-cutoff roster fact with a stand-in).
_Avoid_: Lineup (that is a team's five)
