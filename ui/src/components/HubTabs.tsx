/**
 * 중앙 허브 3탭 — 추천&감시(Cockpit) / 전진 채점(Scorecard) / 커넥터 헬스(Health).
 *
 * ── Zero Order Surface (절대 준수) ──────────────────────────────────────
 * 이 컴포넌트(및 하위)에는 매수·매도 주문 버튼, 주문 모달, 수량 입력,
 * 주문 실행 버튼이 존재하지 않는다. 추천 종목은 "참고 가이드" 라벨과
 * 참고 가격만 표시하며, 실제 주문은 토스 앱/WTS에서 사용자가 직접 한다.
 */

import { useState } from "react";
import type {
  RecommendedPickView,
  ScorecardResponse,
  ConnectorHealthResponse,
  WatchlistHoldingView,
} from "../api/types";

export type HubTab = "cockpit" | "scorecard" | "health";

interface CockpitTabProps {
  picks: RecommendedPickView[];
  traceMode: boolean;
  onToggleTrace: () => void;
  holdings: WatchlistHoldingView[];
  onAddHolding: (ticker: string, nameKo: string) => void;
  onRemoveHolding: (id: string) => void;
  onSetFocus: (ticker: string) => void;
  rotateAlert: string | null;
  offline: boolean;
}

export function CockpitTab(props: CockpitTabProps): JSX.Element {
  const {
    picks, traceMode, onToggleTrace, holdings,
    onAddHolding, onRemoveHolding, onSetFocus, rotateAlert, offline,
  } = props;
  const [ticker, setTicker] = useState("");
  const [nameKo, setNameKo] = useState("");

  return (
    <div data-testid="tab-cockpit">
      {rotateAlert ? (
        <div className="rotate-banner" role="alert" data-testid="rotate-banner">
          ⚠ ROTATE 교체 경보 — {rotateAlert}
        </div>
      ) : null}

      <button
        type="button"
        className={`trace-toggle${traceMode ? " on" : ""}`}
        onClick={onToggleTrace}
        aria-pressed={traceMode}
        data-testid="trace-toggle"
      >
        [TRACE FLOW] {traceMode ? "ON — 원인 셀 점등 중" : "OFF"}
      </button>

      {offline ? (
        <div className="empty-hint">
          백엔드 미연결 — 내장 데모 추천 표시 중 (읽기 전용)
        </div>
      ) : null}

      <div className="section-title">TODAY'S PICKS #1~#3</div>
      {picks.length === 0 ? (
        <div className="empty-hint">오늘 지정된 추천 종목이 없습니다.</div>
      ) : (
        picks.map((p) => (
          <PickCard
            key={p.ticker}
            pick={p}
            traceMode={traceMode}
            onFocus={() => onSetFocus(p.ticker)}
          />
        ))
      )}

      <div className="section-title">보유·관리 종목 감시</div>
      <form
        className="watch-form"
        onSubmit={(e) => {
          e.preventDefault();
          const t = ticker.trim();
          if (!t) return;
          onAddHolding(t, nameKo.trim() || t);
          setTicker("");
          setNameKo("");
        }}
      >
        <input
          placeholder="종목코드 (예: 005930)"
          value={ticker}
          onChange={(e) => setTicker(e.target.value)}
          aria-label="종목코드"
        />
        <input
          placeholder="종목명 (선택)"
          value={nameKo}
          onChange={(e) => setNameKo(e.target.value)}
          aria-label="종목명"
        />
        <button type="submit" className="tb-btn">추가</button>
      </form>
      <div className="watch-list">
        {holdings.map((h) => (
          <div className="watch-row" key={h.id} data-testid={`watch-${h.ticker}`}>
            {h.is_focus ? <span className="focus-star">★</span> : null}
            <span className="pick-name" style={{ fontSize: 10.5 }}>{h.name_ko}</span>
            <span className="pick-ticker">{h.ticker}</span>
            {h.alert_level !== "NONE" ? (
              <span className={`alert-tag alert-${h.alert_level}`}>{h.alert_level}</span>
            ) : null}
            <button
              type="button"
              className="icon-btn"
              title="포커스 감시"
              onClick={() => onSetFocus(h.ticker)}
            >
              ◎
            </button>
            <button
              type="button"
              className="icon-btn"
              title="삭제"
              onClick={() => onRemoveHolding(h.id)}
            >
              ✕
            </button>
          </div>
        ))}
      </div>
    </div>
  );
}

function PickCard(props: { pick: RecommendedPickView; traceMode: boolean; onFocus: () => void }): JSX.Element {
  const { pick, traceMode, onFocus } = props;
  return (
    <article
      className={`pick-card${traceMode ? " trace-mode" : ""}`}
      data-testid={`pick-${pick.ticker}`}
      data-jev={pick.jev_verdict}
    >
      <div className="pick-head">
        <span className="pick-rank">#{pick.rank}</span>
        <span className="pick-name">{pick.name_ko}</span>
        <span className="pick-ticker">{pick.ticker}</span>
        <span className={`jev-badge jev-${pick.jev_verdict}`}>{pick.jev_verdict}</span>
      </div>
      <div className="guide-prices">
        <span>진입 <b>{pick.ref_entry?.toLocaleString() ?? "—"}</b></span>
        <span>목표 <b>{pick.ref_target?.toLocaleString() ?? "—"}</b></span>
        <span>손절 <b>{pick.ref_stop?.toLocaleString() ?? "—"}</b></span>
        <button type="button" className="trace-toggle" style={{ marginLeft: "auto", marginBottom: 0 }} onClick={onFocus}>
          포커스 감시
        </button>
      </div>
      <div className="guide-label">
        참고 가이드 (실제 주문은 토스 앱/WTS에서 직접 수행)
      </div>
    </article>
  );
}

export function ScorecardTab(props: { scorecard: ScorecardResponse | null }): JSX.Element {
  const { scorecard } = props;
  if (!scorecard) {
    return <div className="empty-hint">채점 데이터 로딩 중…</div>;
  }
  const s = scorecard.summary;
  return (
    <div data-testid="tab-scorecard">
      <div className="kpi-grid">
        <div className="kpi-card">
          <div className="kpi-value" data-testid="kpi-hit-rate">{s.hit_rate_pct.toFixed(1)}%</div>
          <div className="kpi-label">적중률 ({s.total_scored}건)</div>
        </div>
        <div className="kpi-card">
          <div className={`kpi-value ${s.avg_return_pct >= 0 ? "good" : "bad"}`}>
            {s.avg_return_pct >= 0 ? "+" : ""}{s.avg_return_pct.toFixed(2)}%
          </div>
          <div className="kpi-label">평균 수익률</div>
        </div>
        <div className="kpi-card">
          <div className={`kpi-value ${s.cumulative_return_pct >= 0 ? "good" : "bad"}`}>
            {s.cumulative_return_pct >= 0 ? "+" : ""}{s.cumulative_return_pct.toFixed(2)}%
          </div>
          <div className="kpi-label">누적 수익률</div>
        </div>
      </div>
      <div className="section-title">일별 채점 내역</div>
      <table className="score-table">
        <thead>
          <tr>
            <th>날짜</th><th>지정</th><th>적중</th><th>미적중</th><th>적중률</th><th>평균수익</th><th>누적</th>
          </tr>
        </thead>
        <tbody>
          {scorecard.daily_records.map((r) => (
            <tr key={r.date}>
              <td>{r.date}</td>
              <td>{r.picks_count}</td>
              <td>{r.hits}</td>
              <td>{r.misses}</td>
              <td>{r.hit_rate_pct.toFixed(1)}%</td>
              <td className={r.avg_return_pct >= 0 ? "circuit-CLOSED" : "circuit-OPEN"}>
                {r.avg_return_pct >= 0 ? "+" : ""}{r.avg_return_pct.toFixed(2)}%
              </td>
              <td>{r.cumulative_return_pct >= 0 ? "+" : ""}{r.cumulative_return_pct.toFixed(2)}%</td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}

export function HealthTab(props: { health: ConnectorHealthResponse | null }): JSX.Element {
  const { health } = props;
  const [catFilter, setCatFilter] = useState("ALL");
  const [tierFilter, setTierFilter] = useState("ALL");

  if (!health) return <div className="empty-hint">커넥터 헬스 로딩 중…</div>;

  const cats = ["ALL", ...Array.from(new Set(health.connectors.map((c) => c.category))).sort()];
  const tiers = ["ALL", ...Array.from(new Set(health.connectors.map((c) => c.tier))).sort()];
  const rows = health.connectors.filter(
    (c) =>
      (catFilter === "ALL" || c.category === catFilter) &&
      (tierFilter === "ALL" || c.tier === tierFilter),
  );

  return (
    <div data-testid="tab-health">
      <div className="filter-row">
        <label>
          카테고리{" "}
          <select value={catFilter} onChange={(e) => setCatFilter(e.target.value)}>
            {cats.map((c) => <option key={c} value={c}>{c}</option>)}
          </select>
        </label>
        <label>
          티어{" "}
          <select value={tierFilter} onChange={(e) => setTierFilter(e.target.value)}>
            {tiers.map((t) => <option key={t} value={t}>{t}</option>)}
          </select>
        </label>
        <span style={{ color: "var(--text-dim)" }}>{rows.length} / {health.connectors.length}</span>
      </div>
      <table className="health-table">
        <thead>
          <tr>
            <th>site_id</th><th>카테</th><th>티어</th><th>회로</th><th>지연</th><th>토큰</th><th>.env 키</th>
          </tr>
        </thead>
        <tbody>
          {rows.map((c) => (
            <tr key={c.site_id}>
              <td title={c.domain}>{c.site_id}</td>
              <td>{c.category}</td>
              <td>{c.tier.replace("T0_", "").replace("T1_", "").replace("T2_", "").replace("T3_", "")}</td>
              <td><span className={`circuit-${c.circuit_state}`}>{c.circuit_state}</span></td>
              <td>{c.latency_ms == null ? "—" : `${c.latency_ms}ms`}</td>
              <td>{c.token_bucket.remaining}/{c.token_bucket.capacity}</td>
              <td>
                {c.env_keys_ok ? (
                  <span className="circuit-CLOSED">OK</span>
                ) : (
                  <span className="env-missing">누락 {c.missing_env_keys.join(",")}</span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
