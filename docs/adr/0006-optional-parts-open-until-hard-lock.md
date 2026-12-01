# The optional parts of a Prediction stay open, and hidden, until Hard Lock

_Amends ADR-0003 for the Exact Score and the MVP Pick. Operator decision, 2026-12-01._

Spec #77 gave the Exact Score and the MVP Pick the Lock and Reveal of the winner pick. Members pick winners a day early, so the humans' early Reveal Locked the Match long before HLTV announced the lineups: the MVP Pick, and a late Exact Score, could never be made. So the optional parts get their own window. The winner pick is unchanged: an early Reveal (or the end of the final edit window) Locks it for the humans for good. From then until the Match's Hard Lock, a human Member who has a winner pick may still set, change or clear their Exact Score and MVP Pick, as long as the write keeps that winner pick.

ADR-0003's reason applies to the parts now, so they are kept out of sight the same way a Bot User's view is: until the Hard Lock no viewer is shown another Member's Exact Score or MVP Pick, nor how they scored, nor the Rationale's `p_score` and `mvp_form` that would give them away, even after the early Reveal. The winner picks are revealed at the early Reveal as before. A viewer always sees their own parts.

## Consequences

- `PUT .../prediction` after the humans' Lock and before the Hard Lock accepts a body whose `team_id` is the stored winner pick and writes its parts (and Rationale) with the usual validation. A changed winner, a Member with no counted Prediction, and anything after the Hard Lock are 409 `match_locked`. The store write (`store::predictions::update_parts`) is one conditional `UPDATE`: no stored Hard Lock, the stored winner equal to `team_id`. It never creates a Prediction, opens the final edit window, or changes a Lock or Reveal stamp.
- The early Reveal still never waits for the parts, and they still cannot reopen the Match.
- Bot Users are unchanged: they could already change everything until Hard Lock, and see no revealed Prediction before it.
- Humans see another Member's parts later than before (at Hard Lock instead of the early Reveal), Bot Users' parts included.
- A late change moves the Prediction's `updated_at`, and with it its place in the revealed list. That tells others that something changed, not what.
- Scoring, Overrides, archive and notifications are unchanged. Every part is scored only on a finished Match, and a Match finishes after its Hard Lock.
