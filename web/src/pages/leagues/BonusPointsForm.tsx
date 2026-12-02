import { useState } from "react";
import { useTranslation } from "react-i18next";

import { ConfirmDialog } from "../../components/ConfirmDialog";
import { saveBonusPoints, type BonusPoints, type LeagueDetail } from "./api";

/** The largest value either setting may take (the server refuses more). */
const MAX = 10;

/**
 * Exact Score Points and MVP Pick Points (creator only, ADR-0007): what a
 * correct optional part earns, not multiplied by the Stage's Points. Saving
 * recalculates every completed Match, so it asks first with the same dialog as
 * the Stage Points form.
 */
export function BonusPointsForm({ league, reload }: { league: LeagueDetail; reload: () => void }) {
  const { t } = useTranslation("leagues");
  const [changes, setChanges] = useState<Partial<Record<keyof BonusPoints, string>>>({});
  const [confirming, setConfirming] = useState(false);
  const dirty = Object.keys(changes).length > 0;
  const fields: { key: keyof BonusPoints; label: string }[] = [
    { key: "exact_score_points", label: t("bonusPoints.exactScore") },
    { key: "mvp_points", label: t("bonusPoints.mvp") },
  ];
  const value = (key: keyof BonusPoints) => changes[key] ?? String(league[key]);

  return (
    <>
      <form
        className="flex flex-col gap-3 px-4 pb-4"
        onSubmit={(event) => {
          event.preventDefault();
          if (dirty) setConfirming(true);
        }}
      >
        <p className="text-sm leading-6 text-mute">{t("bonusPoints.title")}</p>
        {fields.map(({ key, label }) => (
          <label key={key} className="flex items-center justify-between gap-3 text-sm">
            <span className="min-w-0">{label}</span>
            <input
              type="number"
              inputMode="numeric"
              required
              min={0}
              max={MAX}
              step={1}
              value={value(key)}
              onChange={(event) => setChanges({ ...changes, [key]: event.target.value })}
              className="min-h-12 w-24 shrink-0 rounded-xl border border-line bg-raised px-3 text-base text-fg"
            />
          </label>
        ))}
        <button className="btn-ghost self-start" disabled={!dirty}>
          {t("bonusPoints.save")}
        </button>
      </form>
      <ConfirmDialog
        open={confirming}
        onClose={() => setConfirming(false)}
        title={t("stagePoints.confirmTitle")}
        body={t("stagePoints.recalculate")}
        confirmLabel={t("stagePoints.confirmAction")}
        tone="primary"
        onConfirm={async () => {
          await saveBonusPoints(league.id, {
            exact_score_points: Number(value("exact_score_points")),
            mvp_points: Number(value("mvp_points")),
          });
          setChanges({});
          reload();
        }}
      />
    </>
  );
}
