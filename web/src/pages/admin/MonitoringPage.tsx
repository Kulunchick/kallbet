import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import { errorMessage } from "../../api/client";
import { useLoad } from "../../api/useLoad";
import {
  getMonitoring,
  type CollectorHealth,
  type Hltv,
  type Interval,
  type MonitoringReport,
  type Scores,
  type VersionMetrics,
} from "./api";

/** The report is pushed every few minutes; the page refetches this often. */
const REFRESH_MS = 60_000;

type Window = "rolling_30d" | "all_time";

const pct = (x: number) => `${(x * 100).toFixed(1)}%`;
const signed = (x: number, digits: number) => `${x >= 0 ? "+" : "−"}${Math.abs(x).toFixed(digits)}`;

function duration(seconds: number | null): string {
  if (seconds === null) return "—";
  if (seconds < 3600) return `${Math.round(seconds / 60)} min`;
  if (seconds < 172800) return `${(seconds / 3600).toFixed(1)} h`;
  return `${Math.round(seconds / 86400)} d`;
}

const when = (iso: string | null) => (iso === null ? "—" : new Date(iso).toLocaleString());

function Tone({ state, children }: { state: string; children: string }) {
  const tone =
    state === "ok" || state === "active"
      ? "text-emerald-b"
      : state === "stopped" || state === "stale"
        ? "text-danger"
        : "text-mute";
  return <span className={`font-semibold ${tone}`}>{children}</span>;
}

function HltvCard({ hltv }: { hltv: Hltv }) {
  const { t } = useTranslation("admin");
  return (
    <div className="card flex flex-col gap-2 p-4 text-sm">
      <h3 className="font-bold">{t("hltv.title")}</h3>
      <p>
        {t("hltv.state")}: <Tone state={hltv.state}>{t(`hltv.states.${hltv.state}`)}</Tone>
      </p>
      {hltv.stop && (
        <p className="text-danger" role="alert">
          {t("hltv.stopped", {
            at: when(hltv.stop.stopped_at),
            status: hltv.stop.status,
            reason: hltv.stop.reason,
            path: hltv.stop.path,
          })}
        </p>
      )}
      <p>{t("hltv.budgetToday", { spent: hltv.today.spent, budget: hltv.daily_budget })}</p>
      <p className="text-xs text-mute">
        {t("hltv.recent")}: {hltv.recent.map((d) => `${d.day.slice(5)}: ${d.spent}`).join(" · ")}
      </p>
    </div>
  );
}

function Collectors({ rows }: { rows: CollectorHealth[] }) {
  const { t } = useTranslation("admin");
  return (
    <div className="card overflow-x-auto">
      <table className="w-full text-sm">
        <thead>
          <tr className="border-b border-line text-left text-xs uppercase tracking-wide text-mute">
            <th scope="col" className="px-3 py-3">{t("collectors.name")}</th>
            <th scope="col" className="px-3 py-3">{t("collectors.state")}</th>
            <th scope="col" className="px-3 py-3">{t("collectors.last")}</th>
            <th scope="col" className="px-3 py-3 text-right">{t("collectors.lag")}</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((c) => (
            <tr key={c.name} className="border-b border-line last:border-b-0">
              <td className="px-3 py-3">{c.label}</td>
              <td className="px-3 py-3">
                <Tone state={c.state}>{t(`collectors.states.${c.state}`)}</Tone>
                {c.stop_reason && <span className="text-xs text-mute"> ({c.stop_reason})</span>}
              </td>
              <td className="px-3 py-3 text-mute">{when(c.last_success_at)}</td>
              <td className="px-3 py-3 text-right text-mute">
                {duration(c.lag_seconds)} / {duration(c.max_lag_seconds)}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

function Range({ interval, digits, scale }: { interval: Interval | null; digits: number; scale: number }) {
  const { t } = useTranslation("admin");
  if (interval === null) return <span className="text-mute">{t("forecaster.needMore")}</span>;
  return (
    <span>
      [{signed(interval.low * scale, digits)}, {signed(interval.high * scale, digits)}]
    </span>
  );
}

function Reliability({ scores }: { scores: Scores }) {
  const { t } = useTranslation("admin");
  return (
    <table className="w-full text-xs">
      <caption className="pb-1 text-left text-mute">{t("forecaster.reliability")}</caption>
      <thead>
        <tr className="text-left uppercase tracking-wide text-mute">
          <th scope="col" className="py-1">{t("forecaster.bin")}</th>
          <th scope="col" className="py-1 text-right">n</th>
          <th scope="col" className="py-1 text-right">{t("forecaster.predicted")}</th>
          <th scope="col" className="py-1 text-right">{t("forecaster.observed")}</th>
        </tr>
      </thead>
      <tbody>
        {scores.reliability.map((b) => (
          <tr key={b.lo} className="border-t border-line">
            <td className="py-1">{`${Math.round(b.lo * 100)}–${Math.round(b.hi * 100)}%`}</td>
            <td className="py-1 text-right">{b.n}</td>
            <td className="py-1 text-right">{b.mean_p === null ? "—" : pct(b.mean_p)}</td>
            <td className="py-1 text-right">{b.observed === null ? "—" : pct(b.observed)}</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

function Version({ v }: { v: VersionMetrics }) {
  const { t } = useTranslation("admin");
  const reasons = Object.entries(v.fallbacks.by_reason);
  return (
    <div className="card flex flex-col gap-3 p-4 text-sm">
      <h3 className="font-bold">
        {v.variant} <span className="font-normal text-mute">{v.model_version}</span>
      </h3>
      <p>
        {t("forecaster.counts", { forecasts: v.forecasts, scored: v.scored })}
        {" · "}
        {t("forecaster.fallbackRate", { rate: pct(v.fallbacks.rate) })}
        {reasons.length > 0 &&
          ` (${reasons.map(([r, n]) => `${t(`forecaster.reasons.${r}`, { defaultValue: r })}: ${n}`).join(", ")})`}
      </p>
      {v.model === null ? (
        <p className="text-mute">{t("forecaster.noScored")}</p>
      ) : (
        <>
          <table className="w-full text-sm">
            <thead>
              <tr className="text-left text-xs uppercase tracking-wide text-mute">
                <th scope="col" className="py-1">{t("forecaster.metric")}</th>
                <th scope="col" className="py-1 text-right">{t("forecaster.model")}</th>
                <th scope="col" className="py-1 text-right">{t("forecaster.anchor")}</th>
                <th scope="col" className="py-1 text-right">{t("forecaster.difference")}</th>
                <th scope="col" className="py-1 text-right">{t("forecaster.interval")}</th>
              </tr>
            </thead>
            <tbody>
              <tr className="border-t border-line">
                <td className="py-1">{t("forecaster.n")}</td>
                <td className="py-1 text-right">{v.model.n}</td>
                <td className="py-1 text-right">{v.anchor?.n ?? "—"}</td>
                <td className="py-1 text-right text-mute" colSpan={2}>
                  {t("forecaster.paired", { n: v.versus?.paired ?? 0 })}
                </td>
              </tr>
              <tr className="border-t border-line">
                <td className="py-1">{t("forecaster.accuracy")}</td>
                <td className="py-1 text-right">{pct(v.model.accuracy)}</td>
                <td className="py-1 text-right">{v.anchor ? pct(v.anchor.accuracy) : "—"}</td>
                <td className="py-1 text-right">
                  {v.versus ? `${signed(v.versus.accuracy_diff * 100, 1)} pp` : "—"}
                </td>
                <td className="py-1 text-right">
                  {v.versus && <Range interval={v.versus.accuracy_diff_interval} digits={1} scale={100} />}
                </td>
              </tr>
              <tr className="border-t border-line">
                <td className="py-1">{t("forecaster.logLoss")}</td>
                <td className="py-1 text-right">{v.model.log_loss.toFixed(3)}</td>
                <td className="py-1 text-right">{v.anchor ? v.anchor.log_loss.toFixed(3) : "—"}</td>
                <td className="py-1 text-right">{v.versus ? signed(v.versus.log_loss_diff, 3) : "—"}</td>
                <td className="py-1 text-right">
                  {v.versus && <Range interval={v.versus.log_loss_diff_interval} digits={3} scale={1} />}
                </td>
              </tr>
              <tr className="border-t border-line">
                <td className="py-1">Brier</td>
                <td className="py-1 text-right">{v.model.brier.toFixed(3)}</td>
                <td className="py-1 text-right">{v.anchor ? v.anchor.brier.toFixed(3) : "—"}</td>
                <td className="py-1" colSpan={2} />
              </tr>
              <tr className="border-t border-line">
                <td className="py-1">ECE</td>
                <td className="py-1 text-right">{pct(v.model.ece)}</td>
                <td className="py-1 text-right">{v.anchor ? pct(v.anchor.ece) : "—"}</td>
                <td className="py-1" colSpan={2} />
              </tr>
            </tbody>
          </table>
          <p className="text-xs text-mute">{t("forecaster.intervalNote")}</p>
          <Reliability scores={v.model} />
        </>
      )}
    </div>
  );
}

function Forecaster({ report }: { report: MonitoringReport }) {
  const { t } = useTranslation("admin");
  const [window, setWindow] = useState<Window>("rolling_30d");
  const rows = report.forecaster[window];
  return (
    <section className="flex flex-col gap-3">
      <div className="flex items-center justify-between gap-3">
        <h2 className="text-lg font-bold">{t("forecaster.title")}</h2>
        <div role="group" aria-label={t("forecaster.window")} className="flex gap-2 text-sm">
          {(["rolling_30d", "all_time"] as const).map((w) => (
            <button
              key={w}
              type="button"
              aria-pressed={window === w}
              onClick={() => setWindow(w)}
              className={window === w ? "font-bold text-gold-a" : "text-mute hover:text-fg"}
            >
              {t(`forecaster.windows.${w}`)}
            </button>
          ))}
        </div>
      </div>
      {rows.length === 0 && <p className="text-mute">{t("forecaster.empty")}</p>}
      {rows.map((v) => (
        <Version key={`${v.variant}/${v.model_version}`} v={v} />
      ))}
    </section>
  );
}

export function MonitoringPage() {
  const { t } = useTranslation("admin");
  const { result, reload } = useLoad(getMonitoring, []);

  useEffect(() => {
    const id = window.setInterval(reload, REFRESH_MS);
    return () => window.clearInterval(id);
  }, [reload]);

  if (result.state === "loading") return <p className="py-10 text-mute">{t("loading")}</p>;
  if (result.state === "error") {
    return <p className="py-10 text-danger">{errorMessage(t, result.error)}</p>;
  }
  const { report, received_at } = result.data;
  return (
    <div className="flex flex-col gap-6 py-10">
      <header className="flex flex-col gap-1">
        <h1 className="text-2xl font-extrabold text-gold-gradient">{t("title")}</h1>
        <p className="text-xs text-mute">
          {report ? t("updated", { at: when(received_at) }) : t("noReport")}
        </p>
      </header>
      {report && (
        <>
          <section className="flex flex-col gap-3">
            <h2 className="text-lg font-bold">{t("health.title")}</h2>
            <HltvCard hltv={report.health.hltv} />
            <Collectors rows={report.health.collectors} />
            <div className="card overflow-x-auto">
              <table className="w-full text-sm">
                <caption className="px-3 pt-3 text-left text-xs uppercase tracking-wide text-mute">
                  {t("health.featureStore")}
                </caption>
                <thead>
                  <tr className="text-left text-xs uppercase tracking-wide text-mute">
                    <th scope="col" className="px-3 py-2">{t("health.table")}</th>
                    <th scope="col" className="px-3 py-2 text-right">{t("health.rows")}</th>
                    <th scope="col" className="px-3 py-2 text-right">{t("health.newest")}</th>
                  </tr>
                </thead>
                <tbody>
                  {report.health.feature_store.length === 0 && (
                    <tr>
                      <td colSpan={3} className="px-3 py-3 text-mute">{t("health.noStore")}</td>
                    </tr>
                  )}
                  {report.health.feature_store.map((r) => (
                    <tr key={r.table} className="border-t border-line">
                      <td className="px-3 py-2">{r.table}</td>
                      <td className="px-3 py-2 text-right">{r.rows}</td>
                      <td className="px-3 py-2 text-right text-mute">{when(r.newest_finished_at)}</td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          </section>
          <Forecaster report={report} />
        </>
      )}
    </div>
  );
}
