/**
 * 중앙 허브 4탭 — 추천&감시(Cockpit) / 정세 변화 1H(Situation) / 전진 채점(Scorecard) / 커넥터 헬스(Health).
 *
 * ── Zero Order Surface (절대 준수) ──────────────────────────────────────
 * 이 컴포넌트(및 하위)에는 매수·매도 주문 버튼, 주문 모달, 수량 입력,
 * 주문 실행 버튼이 존재하지 않는다. 추천 종목은 "참고 가이드" 라벨과
 * 참고 가격만 표시하며, 실제 주문은 토스 앱/WTS에서 사용자가 직접 한다.
 * [매수 기록] 버튼은 토스 앱/WTS 체결 결과를 보유 목록에 수동 기록하는
 * 100% 읽기 전용 폼(주문 기능 없음)만 연다.
 */

import { useState } from "react";
import type {
  ConnectorHealthResponse,
  EvidenceHeadline,
  HoldingPlaybook,
  HourlySituationResponse,
  PlaybookAction,
  RecommendedPickView,
  ScorecardResponse,
  WatchlistHoldingView,
} from "../api/types";
import { CELL_BY_ID } from "../data/cells";

export type HubTab = "cockpit" | "situation" | "scorecard" | "health";

interface CockpitTabProps {
  picks: RecommendedPickView[];
  traceMode: boolean;
  onToggleTrace: () => void;
  holdings: WatchlistHoldingView[];
  onAddHolding: (ticker: string, nameKo: string) => void;
  onRecordPurchase: (
    ticker: string,
    nameKo: string,
    avgPrice: number | null,
    quantity: number | null,
  ) => void;
  onRemoveHolding: (id: string) => void;
  onSetFocus: (ticker: string) => void;
  rotateAlert: string | null;
  offline: boolean;
  playbooks: HoldingPlaybook[];
  selectedCell: string | null;
  cellEvidence: EvidenceHeadline[];
}

export function CockpitTab(props: CockpitTabProps): JSX.Element {
  const {
    picks, traceMode, onToggleTrace, holdings,
    onAddHolding, onRecordPurchase, onRemoveHolding, onSetFocus, rotateAlert, offline,
    playbooks, selectedCell, cellEvidence,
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

      {/* 상단: 선택 셀 원천 근거 스트립 */}
      <EvidenceStrip selectedCell={selectedCell} evidence={cellEvidence} />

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
            onRecordPurchase={onRecordPurchase}
          />
        ))
      )}

      <div className="section-title">보유·관리 종목 대응책</div>
      {playbooks.length > 0 ? (
        <div className="playbook-list" data-testid="playbook-list">
          {playbooks.map((pb) => (
            <PlaybookCard key={pb.holding_id || pb.ticker} playbook={pb} />
          ))}
        </div>
      ) : (
        <div className="empty-hint">
          보유·관리 종목의 대응책(플레이북)이 아직 없습니다. 보유 종목을 등록하면 1H 정세 체크와
          함께 표시됩니다.
        </div>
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

/** 정보 품질 배지 문구: "품질 A 85점 · U4 · 공식근거". */
function qualityBadgeText(pick: RecommendedPickView): string | null {
  if (pick.quality_score == null && pick.quality_grade == null) return null;
  const grade = pick.quality_grade ?? (pick.quality_score != null ? gradeOf(pick.quality_score) : null);
  const score = pick.quality_score != null ? ` ${Math.round(pick.quality_score)}점` : "";
  const parts = [`품질 ${grade ?? "?"}${score}`];
  if (pick.independent_sources_u != null) parts.push(`U${pick.independent_sources_u}`);
  if (pick.cross_window_k != null) parts.push(`K${pick.cross_window_k}`);
  if (pick.official_source_backed) parts.push("공식근거");
  return parts.join(" · ");
}

function gradeOf(score: number): string {
  if (score >= 85) return "A";
  if (score >= 70) return "B";
  if (score >= 55) return "C";
  return "D";
}

function PickCard(props: {
  pick: RecommendedPickView;
  traceMode: boolean;
  onFocus: () => void;
  onRecordPurchase: (
    ticker: string,
    nameKo: string,
    avgPrice: number | null,
    quantity: number | null,
  ) => void;
}): JSX.Element {
  const { pick, traceMode, onFocus, onRecordPurchase } = props;
  const [recordOpen, setRecordOpen] = useState(false);
  const [avgPrice, setAvgPrice] = useState("");
  const [qty, setQty] = useState("");
  const badge = qualityBadgeText(pick);

  function submitRecord(): void {
    const price = avgPrice.trim() === "" ? null : Number(avgPrice.replace(/[^0-9.]/g, ""));
    const q = qty.trim() === "" ? null : Number(qty.replace(/[^0-9.]/g, ""));
    if (price == null && q == null) {
      // 가격·수량 미입력 시에도 보유 목록 등록은 허용 (폐쇄 폼 아님)
      onRecordPurchase(pick.ticker, pick.name_ko, null, null);
    } else {
      onRecordPurchase(
        pick.ticker,
        pick.name_ko,
        price != null && Number.isFinite(price) ? price : null,
        q != null && Number.isFinite(q) ? q : null,
      );
    }
    setRecordOpen(false);
    setAvgPrice("");
    setQty("");
  }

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
        {badge ? (
          <span
            className={`quality-badge grade-${pick.quality_grade ?? gradeOf(pick.quality_score ?? 0)}`}
            data-testid={`quality-badge-${pick.ticker}`}
            title="정보 품질: 독립 출처 수(U) · 교차 창 수(K) · 공식 출처 근거"
          >
            {badge}
          </span>
        ) : null}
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
      {pick.reasoning_ko ? <div className="pick-reasoning">{pick.reasoning_ko}</div> : null}
      <div className="guide-label">
        참고 가이드 (실제 주문은 토스 앱/WTS에서 직접 수행)
      </div>
      <div className="record-row">
        <button
          type="button"
          className="record-btn"
          data-testid={`record-btn-${pick.ticker}`}
          aria-expanded={recordOpen}
          onClick={() => setRecordOpen((v) => !v)}
        >
          [매수 기록]
        </button>
        <span className="record-note">토스 앱/WTS 매수 체결 수동 기록 · 주문 기능 없음</span>
      </div>
      {recordOpen ? (
        <form
          className="record-form"
          data-testid={`record-form-${pick.ticker}`}
          onSubmit={(e) => {
            e.preventDefault();
            submitRecord();
          }}
        >
          <label>
            평균매수가(원)
            <input
              inputMode="numeric"
              placeholder="예: 71500"
              value={avgPrice}
              onChange={(e) => setAvgPrice(e.target.value)}
              aria-label="평균매수가(원)"
            />
          </label>
          <label>
            수량
            <input
              inputMode="numeric"
              placeholder="예: 10"
              value={qty}
              onChange={(e) => setQty(e.target.value)}
              aria-label="수량"
            />
          </label>
          <button type="submit" className="tb-btn" data-testid={`record-submit-${pick.ticker}`}>
            보유 목록에 기록
          </button>
        </form>
      ) : null}
    </article>
  );
}

/** 액션 등급 → 한국어 배지 라벨. 백엔드 Rust enum 표기와 UI 별칭을 모두 지원. */
function actionLabelKo(action: PlaybookAction | string): string {
  switch (action) {
    case "HOLD":
    case "HOLD_TREND": return "추세 유지";
    case "TRIM_PROFIT":
    case "TAKE_PROFIT_PART": return "분할 익절";
    case "DEFEND_WATCH":
    case "RISK_CAUTION": return "리스크 경계";
    case "CUT_LOSS_ALERT":
    case "STOP_LOSS_WARN": return "손절 경고";
    case "ROTATE_CANDIDATE":
    case "REPLACE_REVIEW": return "교체 검토";
    default: return action;
  }
}

function PlaybookCard(props: { playbook: HoldingPlaybook }): JSX.Element {
  const { playbook: pb } = props;
  const [open, setOpen] = useState(false);
  const pnl = pb.pnl_pct;
  return (
    <article className={`playbook-card urgency-${pb.urgency}`} data-testid={`playbook-${pb.ticker}`}>
      <button
        type="button"
        className="playbook-head"
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
      >
        <span className={`action-badge action-${pb.action}`}>{actionLabelKo(pb.action)}</span>
        <span className="pick-name" style={{ fontSize: 11 }}>{pb.name_ko}</span>
        <span className="pick-ticker">{pb.ticker}</span>
        {pnl != null ? (
          <span className={`pnl-badge ${pnl >= 0 ? "pos" : "neg"}`}>
            {pnl >= 0 ? "+" : ""}{pnl.toFixed(2)}%
          </span>
        ) : null}
        <span className="playbook-chevron">{open ? "▾" : "▸"}</span>
      </button>
      {open ? (
        <div className="playbook-body">
          <div className="pb-grid">
            <span>평균 단가</span>
            <b>{pb.avg_entry_price?.toLocaleString() ?? "—"}</b>
            <span>현재가(참고)</span>
            <b>{pb.current_price_ref?.toLocaleString() ?? "—"}</b>
            <span>수량</span>
            <b>{pb.quantity?.toLocaleString() ?? "—"}</b>
            <span>손절가 참고</span>
            <b className="neg-text">{pb.stop_loss_ref?.toLocaleString() ?? "—"}</b>
            <span>1차 익절 참고</span>
            <b className="pos-text">{pb.take_profit_1_ref?.toLocaleString() ?? "—"}</b>
            <span>2차 익절 참고</span>
            <b className="pos-text">{pb.take_profit_2_ref?.toLocaleString() ?? "—"}</b>
          </div>
          {pb.hourly_situation_impact_ko ? (
            <div className="pb-line"><b>1H 정세 영향</b> {pb.hourly_situation_impact_ko}</div>
          ) : null}
          {pb.action_steps_ko.length > 0 ? (
            <div className="pb-line">
              <b>대응 3단계</b>
              <ol className="pb-steps">
                {pb.action_steps_ko.map((s, i) => <li key={i}>{s}</li>)}
              </ol>
            </div>
          ) : null}
          {pb.invalidation_triggers_ko.length > 0 ? (
            <div className="pb-line">
              <b>무효화 조건</b>
              <ul className="pb-steps">
                {pb.invalidation_triggers_ko.map((s, i) => <li key={i}>{s}</li>)}
              </ul>
            </div>
          ) : null}
          {pb.replace_candidate ? (
            <div className="pb-line">
              <b>교체 후보</b> {pb.replace_candidate.name_ko}({pb.replace_candidate.ticker}) —{" "}
              {pb.replace_candidate.reason_ko}
            </div>
          ) : null}
          {pb.risk_cells_alerting.length > 0 || pb.bullish_cells_lit.length > 0 ? (
            <div className="pb-line">
              <b>셀 근거</b>{" "}
              {[...pb.risk_cells_alerting, ...pb.bullish_cells_lit]
                .map((id) => {
                  const e = CELL_BY_ID.get(id);
                  return `${id}${e ? ` ${e.titleKo}` : ""}`;
                })
                .join(" · ")}
            </div>
          ) : null}
          {pb.evidence_headlines.length > 0 ? (
            <div className="pb-line">
              <b>원천 뉴스 근거</b>
              <ul className="pb-evidence">
                {pb.evidence_headlines.map((ev, i) => (
                  <li key={i}>
                    <a href={ev.url} target="_blank" rel="noreferrer">{ev.title}</a>
                    <span className="ev-meta"> {ev.site_id} · 품질 {Math.round(ev.quality_score)}점</span>
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
          <div className="pb-notice">{pb.read_only_notice_ko}</div>
        </div>
      ) : null}
    </article>
  );
}

/** 선택 셀 원천 근거 스트립 (최대 3건). */
export function EvidenceStrip(props: {
  selectedCell: string | null;
  evidence: EvidenceHeadline[];
}): JSX.Element {
  const { selectedCell, evidence } = props;
  if (!selectedCell) return <></>;
  const title = CELL_BY_ID.get(selectedCell)?.titleKo ?? "";
  const top = evidence.slice(0, 3);
  return (
    <div className="evidence-strip" data-testid="evidence-strip">
      <div className="strip-head">
        선택 셀 {selectedCell}{title ? ` · ${title}` : ""} 원천 근거
      </div>
      {top.length === 0 ? (
        <div className="empty-hint">이 셀의 원천 근거가 아직 없습니다.</div>
      ) : (
        <ul className="strip-list">
          {top.map((ev, i) => (
            <li key={i}>
              <a href={ev.url} target="_blank" rel="noreferrer">{ev.title}</a>
              <span className="ev-meta">
                {" "}{ev.site_id} · {ev.route_tier || "T?"} · 품질 {Math.round(ev.quality_score)}점
              </span>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** MarketRegime 배지 색상 클래스. */
function regimeClass(regime: string): string {
  switch (regime) {
    case "RISK_ON": return "regime-RISK_ON";
    case "NEUTRAL": return "regime-NEUTRAL";
    case "CAUTION": return "regime-CAUTION";
    case "RISK_OFF": return "regime-RISK_OFF";
    default: return "regime-NEUTRAL";
  }
}

function DeltaList(props: {
  items: { cell_id: string; title_ko: string; prev_score: number; curr_score: number; reason_ko: string }[];
  tone: "up" | "down" | "flip";
}): JSX.Element {
  if (props.items.length === 0) return <div className="empty-hint">해당 없음</div>;
  return (
    <ul className={`delta-list tone-${props.tone}`}>
      {props.items.map((d) => (
        <li key={d.cell_id}>
          <b>{d.cell_id}</b> {d.title_ko}{" "}
          <span className="delta-score">
            {(d.prev_score * 100).toFixed(0)} → {(d.curr_score * 100).toFixed(0)}
          </span>
          {d.reason_ko ? <span className="delta-reason"> — {d.reason_ko}</span> : null}
        </li>
      ))}
    </ul>
  );
}

export function SituationTab(props: { situation: HourlySituationResponse | null }): JSX.Element {
  const { situation } = props;
  if (!situation) return <div className="empty-hint">1H 정세 데이터 로딩 중…</div>;
  const latest = situation.latest;
  if (!latest) {
    return (
      <div data-testid="tab-situation">
        <div className="empty-hint">
          아직 1H 정세 체크 결과가 없습니다. 상단 [1H 정세 체크] 버튼을 눌러 실행하세요.
        </div>
      </div>
    );
  }
  return (
    <div data-testid="tab-situation">
      <div className="situation-head">
        <span className={`regime-badge ${regimeClass(latest.regime)}`} data-testid="regime-badge">
          {latest.regime}
        </span>
        {latest.regime_changed && latest.prev_regime ? (
          <span className="regime-change">← {latest.prev_regime}에서 변경</span>
        ) : (
          <span className="regime-change">국면 유지</span>
        )}
        <span className="situation-meta">
          {latest.kst_hour_bucket} 기준 · 점등 {latest.lit_cells_count}셀 · 평균 품질{" "}
          {Math.round(latest.avg_quality_score)}점
        </span>
      </div>
      {latest.summary_ko ? (
        <div className="situation-summary" data-testid="situation-summary">
          {latest.summary_ko}
        </div>
      ) : null}

      <div className="section-title">신규 점등 셀</div>
      <DeltaList items={latest.newly_lit} tone="up" />
      <div className="section-title">약화/소등 셀</div>
      <DeltaList items={latest.cooled_cells} tone="down" />
      <div className="section-title">극성 반전 셀</div>
      <DeltaList items={latest.polarity_flipped} tone="flip" />

      <div className="section-title">섹터 모멘텀</div>
      {latest.sector_shifts.length === 0 ? (
        <div className="empty-hint">해당 없음</div>
      ) : (
        <div className="sector-row">
          {latest.sector_shifts.map((s) => (
            <span
              key={s.category}
              className={`sector-chip bias-${s.bias}`}
              title={`${s.category} 평균 ${(s.avg_score * 100).toFixed(0)}점`}
            >
              {s.category} {s.delta_score >= 0 ? "+" : ""}
              {(s.delta_score * 100).toFixed(0)}
            </span>
          ))}
        </div>
      )}

      <div className="section-title">시간별 변화 타임라인</div>
      {situation.history.length === 0 ? (
        <div className="empty-hint">이력 없음</div>
      ) : (
        <ul className="timeline" data-testid="situation-timeline">
          {situation.history.map((h, i) => (
            <li key={i}>
              <span className="tl-time">{h.kst_hour_bucket || h.checked_at}</span>
              <span className={`regime-badge sm ${regimeClass(h.regime)}`}>{h.regime}</span>
              {h.regime_changed ? <span className="tl-change">변경</span> : null}
              {h.summary_ko ? <span className="tl-summary"> {h.summary_ko}</span> : null}
            </li>
          ))}
        </ul>
      )}

      <div className="section-title">주요 원천 헤드라인</div>
      {latest.top_evidence.length === 0 ? (
        <div className="empty-hint">원천 헤드라인 없음</div>
      ) : (
        <ul className="strip-list">
          {latest.top_evidence.map((ev, i) => (
            <li key={i}>
              <a href={ev.url} target="_blank" rel="noreferrer">{ev.title}</a>
              <span className="ev-meta">
                {" "}{ev.site_id} · {ev.route_tier || "T?"} · 품질 {Math.round(ev.quality_score)}점
              </span>
            </li>
          ))}
        </ul>
      )}

      {latest.holding_alerts_ko.length > 0 ? (
        <>
          <div className="section-title">보유 종목 알림</div>
          <ul className="pb-steps">
            {latest.holding_alerts_ko.map((a, i) => <li key={i}>{a}</li>)}
          </ul>
        </>
      ) : null}
    </div>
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
