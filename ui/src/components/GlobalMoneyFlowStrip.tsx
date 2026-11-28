import type { GlobalMoneyFlowView, HourlySituationSnapshot, JarvisCommandBriefing, PromisingSectorDeskReport, RotationRow } from "../api/types";
import { WINDOWS } from "../data/cells";

const REGIME_LABEL = { RISK_ON: "위험선호", CAUTION: "경계", RISK_OFF: "위험회피", NEUTRAL: "중립" };

export function deriveGlobalMoneyFlow(
  sessionDateKst: string,
  desk: PromisingSectorDeskReport | undefined,
  hourly: HourlySituationSnapshot | null,
  briefing: JarvisCommandBriefing | undefined,
): GlobalMoneyFlowView {
  const shifts = new Map(hourly?.sector_shifts.map((shift) => [shift.category, shift]));
  const sectors = new Map(desk?.sectors.map((sector) => [sector.sector_id, sector]));
  const rows = WINDOWS.flatMap(({ windowId, titleKo }) => {
    const shift = shifts.get(windowId);
    const sector = sectors.get(windowId);
    const metric = shift?.delta_score ?? sector?.delta_score_1h;
    return metric === undefined ? [] : [{
      sectorKey: windowId, labelKo: sector?.sector_name_ko || titleKo, metric,
      windowIds: [windowId],
    }];
  });
  const regime = Object.keys(REGIME_LABEL).find((key) => key === briefing?.regime);
  const asOf = hourly?.checked_at || desk?.generated_at || briefing?.generated_at || null;
  const ordered = [...rows].sort((a, b) => Math.abs(b.metric) - Math.abs(a.metric) ||
    a.sectorKey.localeCompare(b.sectorKey));
  const observedDateKst = asOf && Number.isFinite(Date.parse(asOf))
    ? new Date(Date.parse(asOf) + 9 * 60 * 60 * 1000).toISOString().slice(0, 10).replaceAll("-", "")
    : sessionDateKst;
  return {
    sessionDateKst: observedDateKst, asOf, regime: (regime as GlobalMoneyFlowView["regime"]) ?? hourly?.regime ?? desk?.regime ?? null,
    headlineKo: briefing?.world_headline_ko || hourly?.summary_ko || null,
    basis: rows.some(({ metric }) => metric !== 0) ? "signal" : "unavailable",
    coveredWindows: rows.map(({ sectorKey }) => sectorKey),
    inflow: ordered.filter(({ metric }) => metric > 0),
    outflow: ordered.filter(({ metric }) => metric < 0),
  };
}

function FlowDirection({ rows, basis, direction }: {
  rows: RotationRow[];
  basis: GlobalMoneyFlowView["basis"];
  direction: "inflow" | "outflow";
}): JSX.Element {
  const incoming = direction === "inflow";
  const label = basis === "net-flow" ? incoming ? "유입" : "유출" : incoming ? "신호 강세" : "신호 약세";
  return <span className={incoming ? "signal-good" : "signal-risk"} data-testid={`global-flow-${direction}`}>
    <b>{label}</b>
    {rows.length ? rows.slice(0, 1).map((row) => (
      <span className="macro-sector" key={row.sectorKey} title={[
        row.labelKo, basis === "net-flow" && [row.metric, row.unit].filter((value) => value != null).join(" "),
        row.marketScope, row.investorScope, row.observedAt,
      ].filter(Boolean).join(" · ")}>{row.labelKo}</span>
    )) : <span>—</span>}
  </span>;
}

export function GlobalMoneyFlowStrip({ model, currentDateKst, onOpenSituation }: {
  model: GlobalMoneyFlowView;
  currentDateKst?: string;
  onOpenSituation: () => void;
}): JSX.Element {
  const stale = currentDateKst && model.sessionDateKst && model.sessionDateKst.replaceAll("-", "") !== currentDateKst;
  const basisLabel = stale ? "이전 관측" :
    { "net-flow": "오늘 순수급", signal: "오늘 수급 미확인", unavailable: "수급 데이터 대기" }[model.basis];
  return (
    <section className="global-money-flow-strip" aria-label="전세계 정세와 자금 흐름"
      data-testid="global-money-flow-strip" data-basis={model.basis} data-flow-mask="text">
      <button type="button" className="macro-regime" data-testid="global-macro-regime" onClick={onOpenSituation}
        title={[model.headlineKo, model.asOf].filter(Boolean).join(" · ")}>
        <strong>{model.regime ? REGIME_LABEL[model.regime] : "전세계 정세 확인 중"}</strong>
        <span>1H 정세</span>
      </button>
      <div className="money-directions">
        <FlowDirection rows={model.inflow} basis={model.basis} direction="inflow" />
        <FlowDirection rows={model.outflow} basis={model.basis} direction="outflow" />
      </div>
      <span className="macro-basis" title={[basisLabel, model.asOf, `관측 ${model.coveredWindows.length}/10개 창`].filter(Boolean).join(" · ")}>
        {basisLabel}{model.asOf && Number.isFinite(Date.parse(model.asOf)) &&
          <> · {new Date(model.asOf).toLocaleTimeString("ko-KR", { timeZone: "Asia/Seoul", hour12: false, hour: "2-digit", minute: "2-digit" })}</>}
      </span>
    </section>
  );
}
