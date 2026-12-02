# Match MVP from HLTV series ratings

HLTV is the single Data Source for the Match MVP. Its Match page supplies each player's Rating for the whole series and the maps they played. Every player who played a map and shares the highest displayed Rating counts as the Match MVP. Series ratings have no fallback because the MVP Pick is defined by HLTV's Rating and its displayed precision.

## Consequences

- The guarded HLTV client first requests series totals 30 minutes after a Match is seen Finished, at most hourly thereafter, until totals arrive or 24 hours elapse. The actual start, or Scheduled Start when unavailable, must be within the past 36 hours.
- An MVP Pick is pending while the totals are missing during that window. It is Void if the window expires without totals, the Match is Void, or the picked player played no map.
- The Stop Rule can delay the Match MVP. Winner and Exact Score verdicts still use the usual Match result from the fallback chain.
- A pending MVP Pick on a finished HLTV Match keeps its League eligible for collection after the final. The League archives once those picks settle.
