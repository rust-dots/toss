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

import { useState, type Ref } from "react";
import { JARVIS_READ_ONLY_NOTICE } from "../api/client";
import type {
  BreakingFlashVerdict,
  CellDeltaItem,
  ConnectorHealthResponse,
  EvidenceHeadline,
  FlashStockSelection,
  HoldingInput,
  HoldingPlaybook,
  HourlySituationResponse,
  PlaybookAction,
  RecommendedPickView,
  ScorecardResponse,
  TickMessage,
  WatchlistHoldingView,
} from "../api/types";
import { CELL_BY_ID } from "../data/cells";

interface CockpitTabProps {
  picks: RecommendedPickView[];
  traceTicker: string | null;
  traceError: string | null;
  onToggleTrace: (ticker: string) => void;
  holdings: WatchlistHoldingView[];
  onSaveHolding: (holding: HoldingInput) => Promise<boolean>;
  onRemoveHolding: (id: string) => Promise<boolean>;
  onSetFocus: (ticker: string) => Promise<boolean>;
  holdingBusy: boolean;
  holdingError: string | null;
  watchAlert: TickMessage["watchlist_alert"];
  offline: boolean;
  playbooks: HoldingPlaybook[];
  selectedCell: string | null;
  cellEvidence: EvidenceHeadline[];
  evidenceStatus: string | null;
  pinError: string | null;
  playbookHeadingRef?: Ref<HTMLHeadingElement>;
}

export function CockpitTab(props: CockpitTabProps): JSX.Element {
  const {
    picks, traceTicker, traceError, onToggleTrace, holdings, onSaveHolding, onRemoveHolding,
    onSetFocus, holdingBusy, holdingError, watchAlert, offline, playbooks, selectedCell,
    cellEvidence, evidenceStatus, pinError, playbookHeadingRef,
  } = props;
  const [ticker, setTicker] = useState("");
  const [nameKo, setNameKo] = useState("");
  const [registration, setRegistration] = useState<"WATCH" | "HOLDING">("WATCH");
  const [editingId, setEditingId] = useState<string | null>(null);

  async function registerWatch(): Promise<void> {
    const code = ticker.trim();
    if (!code) return;
    if (await onSaveHolding({ ticker: code, name_ko: nameKo.trim() || code, kind: "WATCH" })) {
      setTicker("");
      setNameKo("");
    }
  }

  return (
    <div data-testid="tab-cockpit">
      {watchAlert && (
        <div className={`rotate-banner alert-${watchAlert.level}`} role="alert" data-testid="rotate-banner">
          {watchAlert.level} 경보 · {watchAlert.ticker}{watchAlert.message_ko && ` — ${watchAlert.message_ko}`}
        </div>
      )}
      {offline && <div className="empty-hint">백엔드 미연결 · 내장 데모 추천 (읽기 전용)</div>}
      {traceError && <div role="alert" className="empty-hint">{traceError}</div>}
      {pinError && <div role="alert" className="empty-hint">{pinError}</div>}
      <EvidenceStrip selectedCell={selectedCell} evidence={cellEvidence} status={evidenceStatus} />

      <div className="section-title">TODAY'S PICKS #1~#3</div>
      {picks.length === 0 ? (
        <div className="empty-hint">오늘 지정된 추천 종목이 없습니다.</div>
      ) : (
        picks.map((pick) => (
          <PickCard
            key={pick.ticker}
            pick={pick}
            traceMode={traceTicker === pick.ticker}
            onToggleTrace={() => onToggleTrace(pick.ticker)}
            onFocus={() => void onSetFocus(pick.ticker)}
            onSaveHolding={onSaveHolding}
            busy={holdingBusy}
          />
        ))
      )}

      <h2 ref={playbookHeadingRef} tabIndex={-1} className="section-title playbook-heading">보유·관리 종목 대응책</h2>
      {playbooks.length > 0 ? (
        <div className="playbook-list" data-testid="playbook-list">
          {playbooks.map((pb) => (
            <PlaybookCard key={pb.holding_id || `${pb.ticker}-${pb.kind}`} playbook={pb} />
          ))}
        </div>
      ) : (
        <div className="empty-hint">등록된 종목의 플레이북이 없습니다.</div>
      )}

      <div className="section-title">보유·관리 종목 감시</div>
      {holdingError && <div role="alert" className="empty-hint">{holdingError}</div>}
      <form className="watch-form" onSubmit={(e) => {
        e.preventDefault();
        if (registration === "WATCH" && !holdingBusy) void registerWatch();
      }}>
        <select
          className="tb-select"
          aria-label="등록 유형"
          value={registration}
          onChange={(e) => setRegistration(e.target.value === "HOLDING" ? "HOLDING" : "WATCH")}
        >
          <option value="WATCH">감시 종목</option>
          <option value="HOLDING">보유 기록</option>
        </select>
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
        {registration === "WATCH" && (
          <button type="submit" className="tb-btn" disabled={holdingBusy || !ticker.trim()}>
            감시 등록
          </button>
        )}
      </form>
      {registration === "HOLDING" && (
        <HoldingRecordForm
          key="register-holding"
          busy={holdingBusy || !ticker.trim()}
          submitLabel="보유 기록 등록"
          onSave={async (values) => {
            const code = ticker.trim();
            const saved = await onSaveHolding({ ...values, ticker: code, name_ko: nameKo.trim() || code, kind: "HOLDING" });
            if (saved) {
              setTicker("");
              setNameKo("");
              setRegistration("WATCH");
            }
          }}
        />
      )}
      <div className="watch-list">
        {holdings.map((holding) => (
          <div key={holding.id} data-testid={`watch-${holding.ticker}`}>
            <div className="watch-row">
              {holding.is_focus && <span className="focus-star" title="포커스 종목">★</span>}
              <span className="pick-name">{holding.name_ko}</span>
              <span className="pick-ticker">{holding.ticker}</span>
              <span>{holding.kind === "WATCH" ? "감시" : "보유"}</span>
              {holding.kind !== "WATCH" && holding.quantity != null && (
                <span>{holding.quantity.toLocaleString("ko-KR")}주 · {won(holding.avg_price)}</span>
              )}
              {holding.alert_level !== "NONE" && (
                <span className={`alert-tag alert-${holding.alert_level}`}>{holding.alert_level}</span>
              )}
              {holding.kind !== "WATCH" && (
                <button type="button" className="icon-btn" aria-expanded={editingId === holding.id} disabled={holdingBusy}
                  onClick={() => setEditingId((id) => id === holding.id ? null : holding.id)}>
                  수정
                </button>
              )}
              <button type="button" className="icon-btn" title="포커스 감시" disabled={holdingBusy}
                aria-pressed={holding.is_focus} onClick={() => void onSetFocus(holding.ticker)}>
                ◎
              </button>
              <button type="button" className="icon-btn" title="삭제" disabled={holdingBusy}
                onClick={() => void onRemoveHolding(holding.id)}>
                ✕
              </button>
            </div>
            {holding.notes && <div className="watch-note">{holding.notes}</div>}
            {holding.alert_message_ko && <div className="watch-note">{holding.alert_message_ko}</div>}
            {editingId === holding.id && (
              <HoldingRecordForm
                key={holding.id}
                holding={holding}
                busy={holdingBusy}
                submitLabel="수정 저장"
                onCancel={() => setEditingId(null)}
                onSave={async (values) => {
                  if (await onSaveHolding({ ...values, ticker: holding.ticker, name_ko: holding.name_ko, kind: "HOLDING" })) {
                    setEditingId(null);
                  }
                }}
              />
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

type HoldingRecordValues = Required<Pick<HoldingInput, "avg_price" | "quantity" | "notes">>;

function HoldingRecordForm({
  holding, busy, submitLabel, onSave, onCancel, testTicker,
}: {
  holding?: WatchlistHoldingView;
  busy: boolean;
  submitLabel: string;
  onSave: (values: HoldingRecordValues) => Promise<void>;
  onCancel?: () => void;
  testTicker?: string;
}): JSX.Element {
  const [avgPrice, setAvgPrice] = useState(holding?.avg_price?.toString() ?? "");
  const [qty, setQty] = useState(holding?.quantity?.toString() ?? "");
  const [notes, setNotes] = useState(holding?.notes ?? "");
  const [validationError, setValidationError] = useState<string | null>(null);

  async function submitRecord(): Promise<void> {
    const quantity = Number(qty.trim());
    const priceInput = avgPrice.trim();
    const price = Number(priceInput.replaceAll(",", ""));
    const memo = notes.trim();
    if (!/^\d+$/.test(qty.trim()) || !Number.isSafeInteger(quantity) || quantity <= 0) {
      setValidationError("수량은 양의 정수로 입력하세요.");
      return;
    }
    if (!/^(?:\d+|\d{1,3}(?:,\d{3})+)(?:\.\d+)?$/.test(priceInput) || !Number.isFinite(price) || price <= 0) {
      setValidationError("평균매수가는 유한한 양수로 입력하세요.");
      return;
    }
    if (memo.length > 500 || /[\u0000-\u001f\u007f]/u.test(memo)) {
      setValidationError("메모는 제어 문자 없이 500자 이내로 입력하세요.");
      return;
    }
    setValidationError(null);
    await onSave({ avg_price: price, quantity, notes: memo });
  }

  return (
    <form
      className="record-form"
      data-testid={testTicker ? `record-form-${testTicker}` : undefined}
      onSubmit={(e) => {
        e.preventDefault();
        if (!busy) void submitRecord();
      }}
    >
      <label>평균매수가(원)
        <input inputMode="decimal" placeholder="예: 71500" value={avgPrice} onChange={(e) => setAvgPrice(e.target.value)} />
      </label>
      <label>수량
        <input inputMode="numeric" placeholder="예: 10" value={qty} onChange={(e) => setQty(e.target.value)} />
      </label>
      <label>메모
        <input value={notes} onChange={(e) => setNotes(e.target.value)} />
      </label>
      <button type="submit" className="tb-btn" disabled={busy} data-testid={testTicker ? `record-submit-${testTicker}` : undefined}>
        {submitLabel}
      </button>
      {onCancel && <button type="button" className="tb-btn" onClick={onCancel}>취소</button>}
      {validationError && <div role="alert">{validationError}</div>}
    </form>
  );
}

function won(value: number | null | undefined): string {
  return value == null ? "—" : `${value.toLocaleString("ko-KR")}원`;
}

const BREAKING_FILTERS = [
  { id: "all", label: "전체" },
  { id: "buy", label: "매수 선별" },
  { id: "sell", label: "매도·회피" },
  { id: "held", label: "내 보유 직결" },
] as const;

type FlashTrace = (flash: BreakingFlashVerdict, selection: FlashStockSelection, cells: string[]) => void;

export function flashTraceKey(flash: BreakingFlashVerdict, selection: FlashStockSelection): string {
  return JSON.stringify([flash.flash_id, selection.ticker, selection.action]);
}

const FLASH_TIME = new Intl.DateTimeFormat("ko-KR", {
  timeZone: "Asia/Seoul", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", hourCycle: "h23",
});

export function BreakingTab({ flashes, activeTrace, onTrace }: {
  flashes?: BreakingFlashVerdict[];
  activeTrace?: string | null;
  onTrace: FlashTrace;
}): JSX.Element {
  const [filter, setFilter] = useState<(typeof BREAKING_FILTERS)[number]["id"]>("all");
  const rows = (flashes ?? []).flatMap((flash) => {
    const buy = filter === "sell" ? [] : flash.buy_candidates.filter((row) => filter !== "held" || row.is_held);
    const sell = filter === "buy" ? [] : flash.sell_avoid_candidates.filter((row) => filter !== "held" || row.is_held);
    return filter === "all" || buy.length > 0 || sell.length > 0 ? [{ flash, buy, sell }] : [];
  });
  return (
    <section className="breaking-feed" aria-label="속보 대응" data-testid="tab-breaking">
      <div className="breaking-controls">
        <div className="breaking-filters" role="group" aria-label="속보 필터">
          {BREAKING_FILTERS.map(({ id, label }) => (
            <button type="button" className="tb-btn" key={id} aria-pressed={id === filter} onClick={() => setFilter(id)}>
              {label}
            </button>
          ))}
        </div>
        <p className="jarvis-notice">{JARVIS_READ_ONLY_NOTICE}</p>
      </div>
      {rows.length === 0 && (
        <p className="empty-hint">
          {flashes === undefined ? "속보 데이터 수신 대기 중입니다." : "표시할 속보가 없습니다."}
        </p>
      )}
      {rows.map(({ flash, buy, sell }) => {
        const published = Date.parse(flash.published_at);
        const urgencyTone = flash.urgency === "CRITICAL" ? "critical" : flash.urgency === "HIGH" ? "high" : "normal";
        return (
          <article className="flash-card" key={flash.flash_id}>
            <div className="flash-meta">
              <span className={`flash-urgency flash-${urgencyTone}`}>{flash.urgency}</span>
              <span title={flash.site_id}>{flash.source_domain || flash.site_id}</span>
              <span>{flash.category}</span>
              <span>{flash.quality_grade ? `품질 ${flash.quality_grade} · ${Math.round(flash.quality_score)}점` : "품질 미확인"}</span>
              {Number.isFinite(published) ? (
                <time dateTime={flash.published_at}>{FLASH_TIME.format(published)} KST</time>
              ) : <span>발행 시각 미확인</span>}
            </div>
            <h3>
              {/^https?:\/\//i.test(flash.url)
                ? <a href={flash.url} target="_blank" rel="noreferrer">{flash.title}</a>
                : flash.title}
            </h3>
            {flash.jarvis_verdict_ko && <p className="flash-verdict">{flash.jarvis_verdict_ko}</p>}
            <FlashSelections flash={flash} selections={buy} tone="buy" activeTrace={activeTrace} onTrace={onTrace} />
            <FlashSelections flash={flash} selections={sell} tone="sell" activeTrace={activeTrace} onTrace={onTrace} />
          </article>
        );
      })}
    </section>
  );
}

function FlashSelections({ flash, selections, tone, activeTrace, onTrace }: {
  flash: BreakingFlashVerdict;
  selections: FlashStockSelection[];
  tone: "buy" | "sell";
  activeTrace?: string | null;
  onTrace: FlashTrace;
}): JSX.Element | null {
  if (!selections.length) return null;
  return (
    <div className={`flash-selections flash-${tone}`}>
      <h4>{tone === "buy" ? "[매수 선별]" : "[매도·회피 선별]"}</h4>
      <ul>
        {selections.map((row) => {
          const key = flashTraceKey(flash, row);
          const active = key === activeTrace;
          return (
            <li className="flash-stock" key={key}>
              <div className="flash-stock-head">
                <b>{row.name_ko}({row.ticker})</b>
                {tone === "sell" && row.is_held && <span className="flash-urgent-tag">[보유중 즉시 대응]</span>}
                {tone === "sell" && row.is_mine && <span className="flash-urgent-tag">[지뢰 진입금지]</span>}
                <button type="button" className={`trace-toggle${active ? " on" : ""}`}
                  aria-label={`${row.name_ko}(${row.ticker}) [TRACE FLOW]`} aria-pressed={active}
                  onClick={() => onTrace(flash, row, [...new Set([...flash.matched_cells, ...row.matched_cells])])}>
                  [TRACE FLOW]
                </button>
              </div>
              <dl className="flash-prices">
                {tone === "buy" && <>
                  <div><dt>KRX 현재가</dt><dd>{won(row.current_price)}</dd></div>
                  <div><dt>진입 참고가</dt><dd>{won(row.entry_guide)}</dd></div>
                  <div><dt>목표 참고가</dt><dd>{won(row.take_profit_guide)}</dd></div>
                </>}
                <div><dt>손절 참고가</dt><dd>{won(row.stop_loss_guide)}</dd></div>
              </dl>
              {row.reason_ko && <p>{row.reason_ko}</p>}
            </li>
          );
        })}
      </ul>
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
  onToggleTrace: () => void;
  onFocus: () => void;
  onSaveHolding: (holding: HoldingInput) => Promise<boolean>;
  busy: boolean;
}): JSX.Element {
  const { pick, traceMode, onToggleTrace, onFocus, onSaveHolding, busy } = props;
  const [recordOpen, setRecordOpen] = useState(false);
  const badge = qualityBadgeText(pick);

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
        <span>진입 <b>{won(pick.ref_entry)}</b></span>
        <span>목표 <b>{won(pick.ref_target)}</b></span>
        <span>손절 <b>{won(pick.ref_stop)}</b></span>
        <button type="button" className="tb-btn" style={{ marginLeft: "auto" }} onClick={onFocus} disabled={busy}>
          포커스 감시
        </button>
        <button type="button" className={`trace-toggle${traceMode ? " on" : ""}`}
          aria-pressed={traceMode} data-testid={`trace-toggle-${pick.ticker}`} onClick={onToggleTrace}>
          [TRACE FLOW]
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
        <HoldingRecordForm
          busy={busy}
          testTicker={pick.ticker}
          submitLabel="보유 목록에 기록"
          onSave={async (values) => {
            if (await onSaveHolding({ ...values, ticker: pick.ticker, name_ko: pick.name_ko, kind: "HOLDING" })) {
              setRecordOpen(false);
            }
          }}
        />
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
        <span className="pb-urgency">긴급도 {pb.urgency}</span>
        <span className={`alert-tag alert-${pb.alert_level}`}>{pb.alert_level}</span>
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
            <b>{won(pb.avg_entry_price)}</b>
            <span>현재가(참고)</span>
            <b>{won(pb.current_price_ref)}</b>
            <span>수량</span>
            <b>{pb.quantity?.toLocaleString() ?? "—"}</b>
            <span>손절가 참고</span>
            <b className="neg-text">{won(pb.stop_loss_ref)}</b>
            <span>1차 익절 참고</span>
            <b className="pos-text">{won(pb.take_profit_1_ref)}</b>
            <span>2차 익절 참고</span>
            <b className="pos-text">{won(pb.take_profit_2_ref)}</b>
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
              {pb.replace_candidate.confidence != null && ` · 신뢰도 ${Math.round(pb.replace_candidate.confidence * 100)}%`}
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
                    <EvidenceItem evidence={ev} />
                  </li>
                ))}
              </ul>
            </div>
          ) : null}
        </div>
      ) : null}
      <div className="pb-notice">
        {pb.read_only_notice_ko || "읽기 전용 참고 정보 · 실제 매매는 토스 앱/WTS에서 직접 수행"}
      </div>
    </article>
  );
}

/** 선택 셀 원천 근거 스트립 (최대 3건). */
export function EvidenceStrip(props: {
  selectedCell: string | null;
  evidence: EvidenceHeadline[];
  status?: string | null;
}): JSX.Element {
  const { selectedCell, evidence, status } = props;
  if (!selectedCell) return <></>;
  const title = CELL_BY_ID.get(selectedCell)?.titleKo ?? "";
  const top = evidence.slice(0, 3);
  return (
    <div className="evidence-strip" data-testid="evidence-strip">
      <div className="strip-head">
        선택 셀 {selectedCell}{title ? ` · ${title}` : ""} 원천 근거
      </div>
      {status ? (
        <div className="empty-hint" role={status.includes("실패") ? "alert" : "status"}>{status}</div>
      ) : top.length === 0 ? (
        <div className="empty-hint">이 셀의 원천 근거가 아직 없습니다.</div>
      ) : (
        <ul className="strip-list">
          {top.map((ev, i) => (
            <li key={i}>
              <EvidenceItem evidence={ev} />
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

function signed(value: number): string {
  return `${value > 0 ? "+" : ""}${value.toFixed(2)}`;
}

function EvidenceItem({ evidence: ev }: { evidence: EvidenceHeadline }): JSX.Element {
  return (
    <>
      {/^https?:\/\//i.test(ev.url)
        ? <a href={ev.url} target="_blank" rel="noreferrer">{ev.title}</a>
        : <span>{ev.title}</span>}
      <span className="ev-meta">
        {" "}{ev.site_id} · {ev.route_tier || "출처 등급 미확인"} · {ev.published_at || "시각 미확인"}
        {" · "}극성 {signed(ev.polarity)} · 품질 {Math.round(ev.quality_score)}점
      </span>
    </>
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
  items: CellDeltaItem[];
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
            {props.tone === "flip" && ` · 극성 ${signed(d.prev_polarity)} → ${signed(d.curr_polarity)}`}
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
              <EvidenceItem evidence={ev} />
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
  const pending = s.total_scored === 0;
  return (
    <div data-testid="tab-scorecard">
      <div className="kpi-grid">
        <div className="kpi-card">
          <div className="kpi-value" data-testid="kpi-hit-rate">{pending ? "채점 대기" : `${s.hit_rate_pct.toFixed(1)}%`}</div>
          <div className="kpi-label">적중률 ({s.total_scored}건)</div>
        </div>
        <div className="kpi-card">
          <div className={`kpi-value ${s.avg_return_pct >= 0 ? "good" : "bad"}`}>
            {pending ? "—" : `${signed(s.avg_return_pct)}%`}
          </div>
          <div className="kpi-label">평균 수익률</div>
        </div>
        <div className="kpi-card">
          <div className={`kpi-value ${s.cumulative_return_pct >= 0 ? "good" : "bad"}`}>
            {pending ? "—" : `${signed(s.cumulative_return_pct)}%`}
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
              {pending || r.scored_count === 0 ? <td colSpan={5}>채점 대기</td> : (
                <>
                  <td>{r.hits}</td>
                  <td>{r.misses}</td>
                  <td>{r.hit_rate_pct.toFixed(1)}%</td>
                  <td className={r.avg_return_pct >= 0 ? "circuit-CLOSED" : "circuit-OPEN"}>
                    {signed(r.avg_return_pct)}%
                  </td>
                  <td>{signed(r.cumulative_return_pct)}%</td>
                </>
              )}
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
