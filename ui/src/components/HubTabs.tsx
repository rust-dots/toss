/** 보유 감시·정세·채점·커넥터·속보 보기와 원천 근거 패널. */

import { useLayoutEffect, useRef, useState, useSyncExternalStore, type ReactNode, type Ref } from "react";
import { createPortal } from "react-dom";
import { JARVIS_READ_ONLY_NOTICE } from "../api/client";
import type {
  BreakingFlashVerdict,
  CellDeltaItem,
  CellView,
  ConnectorHealthResponse,
  ConnectorsSummary,
  EvidenceHeadline,
  FlashStockSelection,
  HoldingInput,
  HoldingPlaybook,
  HourlySituationResponse,
  PlaybookAction,
  RecommendedPickView,
  ScorecardResponse,
  TickMessage,
  DeskSellAlertItem,
  WatchlistHoldingView,
} from "../api/types";
import { verifiedFlashCells } from "./SignalConvergenceCore";
import { CELL_BY_ID } from "../data/cells";
import { CompactPager, ConnectorStatusRibbon, pageWindow, RegimeThermometer, SectorMomentumBars, WinRateDonut } from "./VizWidgets";

interface HoldingsTabProps {
  picks: RecommendedPickView[];
  holdings: WatchlistHoldingView[];
  onSaveHolding: (holding: HoldingInput) => Promise<boolean>;
  onRemoveHolding: (id: string) => Promise<boolean>;
  onSetFocus: (ticker: string) => Promise<boolean>;
  holdingBusy: boolean;
  holdingError: string | null;
  watchAlert: TickMessage["watchlist_alert"];
  playbooks: HoldingPlaybook[];
  sellAlerts?: readonly DeskSellAlertItem[];
  playbookHeadingRef?: Ref<HTMLHeadingElement>;
  onReviewSell: (ticker: string) => void;
}

export function HoldingsTab({
  picks, holdings, onSaveHolding, onRemoveHolding, onSetFocus, holdingBusy, holdingError, watchAlert,
  playbooks, sellAlerts = [], playbookHeadingRef, onReviewSell,
}: HoldingsTabProps): JSX.Element {
  const [ticker, setTicker] = useState("");
  const [nameKo, setNameKo] = useState("");
  const [overlay, setOverlay] = useState<{ id: string; anchor: HTMLElement }>();
  const playbookHeadingElement = useRef<HTMLHeadingElement | null>(null);
  const [playbookPageNumber, setPlaybookPage] = useState(1);
  const [watchPageNumber, setWatchPage] = useState(1);
  const playbookPage = pageWindow(playbooks.length, 2, playbookPageNumber);
  const watchPage = pageWindow(holdings.length, 3, watchPageNumber);

  function closeOverlay(): void {
    if (overlay?.anchor.isConnected) overlay.anchor.focus({ preventScroll: true });
    setOverlay(undefined);
  }

  function toggleOverlay(id: string, anchor: HTMLElement): void {
    if (overlay?.id === id) closeOverlay();
    else setOverlay({ id, anchor });
  }

  useLayoutEffect(() => {
    if (overlay && !overlay.anchor.isConnected) {
      setOverlay(undefined);
      playbookHeadingElement.current?.focus({ preventScroll: true });
    }
  });

  async function registerWatch(): Promise<void> {
    const code = ticker.trim();
    if (!code) return;
    if (await onSaveHolding({ ticker: code, name_ko: nameKo.trim() || code, kind: "WATCH" })) {
      setTicker("");
      setNameKo("");
    }
  }

  return (
    <div className="cockpit-tab holdings-tab" data-testid="tab-holdings">
      {watchAlert && (
        <div className={`rotate-banner alert-${watchAlert.level}`} role="alert" data-testid="rotate-banner">
          {watchAlert.level} 경보 · {watchAlert.ticker}{watchAlert.message_ko && ` — ${watchAlert.message_ko}`}
        </div>
      )}
      {holdingError && !overlay && <div role="alert" className="holding-error" title={holdingError}>{holdingError}</div>}
      <div className="cockpit-lower-grid">
      <section className="cockpit-col">
      <div className="holding-strip-head">
      <h2 ref={(element) => {
        playbookHeadingElement.current = element;
        if (typeof playbookHeadingRef === "function") playbookHeadingRef(element);
        else if (playbookHeadingRef) Object.assign(playbookHeadingRef, { current: element });
      }} tabIndex={-1} className="section-title playbook-heading">보유·관리 종목 대응책</h2>
      {playbooks.length > 2 && <CompactPager {...playbookPage} label="보유 대응책" onPage={(page) => { closeOverlay(); setPlaybookPage(page); }} />}
      </div>
      {playbooks.length > 0 ? (
        <div className="playbook-list" data-testid="playbook-list">
          {playbooks.slice(playbookPage.rangeStart - 1, playbookPage.rangeEnd).map((pb) => {
            const id = `pb-${pb.holding_id || `${pb.ticker}-${pb.kind}`}`;
            return <PlaybookCard key={id} playbook={pb} overlay={overlay?.id === id ? overlay.anchor : undefined}
              onOpen={(anchor) => toggleOverlay(id, anchor)} onClose={closeOverlay} />;
          })}
        </div>
      ) : (
        <div className="empty-hint">등록된 종목의 플레이북이 없습니다.</div>
      )}
      {sellAlerts.some((alert) => playbooks.some((row) => row.ticker === alert.ticker && row.kind === "HOLDING")) &&
        <section className="holding-sell-alerts" aria-label="보유 매도 알림">
          {sellAlerts.filter((alert) => playbooks.some((row) => row.ticker === alert.ticker && row.kind === "HOLDING"))
            .slice(0, 2).map((alert) => <div key={alert.ticker}>
              <span title={alert.reason_ko}>{alert.urgency} · {alert.name_ko}</span>
              <button type="button" className="tb-btn" onClick={() => onReviewSell(alert.ticker)}>수동 매도 검토</button>
            </div>)}
        </section>}
      </section>
      <section className="cockpit-col">
      <div className="holding-strip-head">
        <h2 className="section-title">보유·관리 종목 감시</h2>
        {holdings.length > 3 && <CompactPager {...watchPage} label="보유·감시 목록" onPage={(page) => { closeOverlay(); setWatchPage(page); }} />}
      </div>
      <form className="watch-form" onSubmit={(e) => {
        e.preventDefault();
        if (!holdingBusy) void registerWatch();
      }}>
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
        <button type="submit" className="tb-btn" disabled={holdingBusy || !ticker.trim()}>감시 등록</button>
        <button type="button" className="tb-btn" disabled={holdingBusy || !ticker.trim()} aria-expanded={overlay?.id === "register"}
          onClick={(event) => toggleOverlay("register", event.currentTarget)}>보유 기록</button>
      </form>
      {overlay?.id === "register" && <FixedOverlay anchor={overlay.anchor} onClose={closeOverlay}>
        <HoldingRecordForm
          key="register-holding"
          busy={holdingBusy || !ticker.trim()}
          submitLabel="보유 기록 등록"
          error={holdingError}
          onCancel={closeOverlay}
          onSave={async (values) => {
            const code = ticker.trim();
            const saved = await onSaveHolding({ ...values, ticker: code, name_ko: nameKo.trim() || code, kind: "HOLDING" });
            if (saved) {
              setTicker("");
              setNameKo("");
              closeOverlay();
            }
          }}
        />
      </FixedOverlay>}
      {picks.length > 0 && <div className="holding-record-shortcuts">
        <span>토스 앱/WTS 매수 체결 수동 기록</span>
        {[...new Map(picks.map((pick) => [pick.ticker, pick])).values()].slice(0, 3).map((pick) => (
          <div key={pick.ticker}>
            <button type="button" className="tb-btn" data-testid={`record-btn-${pick.ticker}`}
              aria-expanded={overlay?.id === `pick-${pick.ticker}`}
              onClick={(event) => toggleOverlay(`pick-${pick.ticker}`, event.currentTarget)}>{pick.name_ko} 매수 기록</button>
            {overlay?.id === `pick-${pick.ticker}` && <FixedOverlay anchor={overlay.anchor} onClose={closeOverlay}>
              <HoldingRecordForm busy={holdingBusy} testTicker={pick.ticker} submitLabel="보유 목록에 기록"
                onCancel={closeOverlay} error={holdingError} onSave={async (values) => {
                  if (await onSaveHolding({ ...values, ticker: pick.ticker, name_ko: pick.name_ko, kind: "HOLDING" })) closeOverlay();
                }} />
            </FixedOverlay>}
          </div>
        ))}
      </div>}
      <div className="watch-list">
        {holdings.slice(watchPage.rangeStart - 1, watchPage.rangeEnd).map((holding) => (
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
              {holding.notes && <span className="watch-note" title={holding.notes}>{holding.notes}</span>}
              {holding.alert_message_ko && <span className="watch-note" title={holding.alert_message_ko}>{holding.alert_message_ko}</span>}
              {holding.kind !== "WATCH" && (
                <button type="button" className="icon-btn" aria-expanded={overlay?.id === `watch-${holding.id}`} disabled={holdingBusy}
                  onClick={(event) => toggleOverlay(`watch-${holding.id}`, event.currentTarget)}>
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
            {holding.kind === "HOLDING" && !sellAlerts.some((alert) => alert.ticker === holding.ticker) &&
              playbooks.some((row) => row.ticker === holding.ticker && row.kind === "HOLDING") &&
              <button type="button" className="tb-btn" onClick={() => onReviewSell(holding.ticker)}>수동 매도 검토</button>}
            {overlay?.id === `watch-${holding.id}` && <FixedOverlay anchor={overlay.anchor} onClose={closeOverlay}>
              <HoldingRecordForm
                key={holding.id}
                holding={holding}
                busy={holdingBusy}
                submitLabel="수정 저장"
                onCancel={closeOverlay}
                error={holdingError}
                onSave={async (values) => {
                  if (await onSaveHolding({ ...values, ticker: holding.ticker, name_ko: holding.name_ko, kind: "HOLDING" })) {
                    closeOverlay();
                  }
                }}
              />
            </FixedOverlay>}
          </div>
        ))}
      </div>
      </section>
      </div>
    </div>
  );
}

type HoldingRecordValues = Required<Pick<HoldingInput, "avg_price" | "quantity" | "notes">>;

function FixedOverlay({ anchor, drawer, onClose, children }: {
  anchor: HTMLElement;
  drawer?: boolean;
  onClose: () => void;
  children: ReactNode;
}): JSX.Element {
  const panel = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    const element = panel.current;
    if (!element) return;
    if (typeof element.showPopover === "function") {
      element.setAttribute("popover", "manual");
      element.showPopover();
    }
    const position = () => {
      const box = anchor.getBoundingClientRect();
      const { offsetWidth: width, offsetHeight: height } = element;
      const margin = 16;
      const hub = anchor.closest(".center-hub")?.getBoundingClientRect();
      const desiredX = drawer && hub ? hub.right - width - margin : box.left;
      const desiredY = drawer && hub ? (hub.top + hub.bottom - height) / 2
        : box.bottom + height + margin <= window.innerHeight ? box.bottom + 6 : box.top - height - 6;
      element.style.left = `${Math.max(margin, Math.min(desiredX, window.innerWidth - width - margin))}px`;
      element.style.top = `${Math.max(46, Math.min(desiredY, window.innerHeight - height - margin))}px`;
    };
    position();
    element.querySelector<HTMLElement>("input, button")?.focus({ preventScroll: true });
    window.addEventListener("resize", position);
    return () => {
      window.removeEventListener("resize", position);
      if (typeof element.hidePopover === "function") element.hidePopover();
    };
  }, [anchor, drawer]);
  return <div ref={panel} className={`fixed-overlay${drawer ? " detail-drawer" : ""}`}
    onKeyDown={(event) => { if (event.key === "Escape") { event.preventDefault(); event.stopPropagation(); onClose(); } }}>
    {children}
  </div>;
}

function HoldingRecordForm({
  holding, busy, submitLabel, onSave, onCancel, testTicker, error,
}: {
  holding?: WatchlistHoldingView;
  busy: boolean;
  submitLabel: string;
  onSave: (values: HoldingRecordValues) => Promise<void>;
  onCancel?: () => void;
  testTicker?: string;
  error?: string | null;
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
      {(validationError || error) && <div className="record-error" role="alert">{validationError || error}</div>}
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
  const [pageNumber, setPage] = useState(1);
  const rows = (flashes ?? []).flatMap((flash) => {
    const buy = filter === "sell" ? [] : flash.buy_candidates.filter((row) => filter !== "held" || row.is_held);
    const sell = filter === "buy" ? [] : flash.sell_avoid_candidates.filter((row) => filter !== "held" || row.is_held);
    return filter === "all" || buy.length > 0 || sell.length > 0 ? [{ flash, buy, sell }] : [];
  });
  const PAGE_SIZE = 4;
  const page = pageWindow(rows.length, PAGE_SIZE, pageNumber);
  return (
    <section className="breaking-feed" aria-label="속보 대응" data-testid="tab-breaking">
      <div className="breaking-controls">
        <div className="breaking-filters" role="group" aria-label="속보 필터">
          {BREAKING_FILTERS.map(({ id, label }) => (
            <button type="button" className="tb-btn" key={id} aria-pressed={id === filter}
              onClick={() => { setFilter(id); setPage(1); }}>
              {label}
            </button>
          ))}
        </div>
        <p className="jarvis-notice">{JARVIS_READ_ONLY_NOTICE}</p>
      </div>
      <div className="breaking-grid">
      {rows.length === 0 && (
        <p className="empty-hint">
          {flashes === undefined ? "속보 데이터 수신 대기 중입니다." : "표시할 속보가 없습니다."}
        </p>
      )}
      {rows.slice(page.rangeStart - 1, page.rangeEnd).map(({ flash, buy, sell }) => {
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
            <div className="flash-candidate-groups">
              <FlashSelections flash={flash} selections={buy} tone="buy" compact={sell.length > 0} activeTrace={activeTrace} onTrace={onTrace} />
              <FlashSelections flash={flash} selections={sell} tone="sell" compact={buy.length > 0} activeTrace={activeTrace} onTrace={onTrace} />
            </div>
          </article>
        );
      })}
      </div>
      <CompactPager {...page} label="속보 페이지" onPage={setPage} />
    </section>
  );
}

function FlashSelections({ flash, selections, tone, compact, activeTrace, onTrace }: {
  flash: BreakingFlashVerdict;
  selections: FlashStockSelection[];
  tone: "buy" | "sell";
  compact: boolean;
  activeTrace?: string | null;
  onTrace: FlashTrace;
}): JSX.Element | null {
  const [pageNumber, setPage] = useState(1);
  if (!selections.length) return null;
  const page = pageWindow(selections.length, compact ? 1 : 2, pageNumber);
  return (
    <div className={`flash-selections flash-${tone}`}>
      <h4>{tone === "buy" ? "[매수 선별]" : "[매도·회피 선별]"}</h4>
      <ul>
        {selections.slice(page.rangeStart - 1, page.rangeEnd).map((row) => {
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
              {row.reason_ko && <p title={row.reason_ko}>{row.reason_ko}</p>}
            </li>
          );
        })}
      </ul>
      {selections.length > 2 && <CompactPager {...page} label={tone === "buy" ? "매수 후보" : "매도·회피 후보"} onPage={setPage} />}
    </div>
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

function PlaybookCard({ playbook: pb, overlay, onOpen, onClose }: {
  playbook: HoldingPlaybook;
  overlay?: HTMLElement;
  onOpen: (anchor: HTMLElement) => void;
  onClose: () => void;
}): JSX.Element {
  const pnl = pb.pnl_pct;
  return (
    <article className={`playbook-card urgency-${pb.urgency}`} data-testid={`playbook-${pb.ticker}`}>
      <button
        type="button"
        className="playbook-head"
        onClick={(event) => onOpen(event.currentTarget)}
        aria-expanded={!!overlay}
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
        <span className="playbook-chevron">{overlay ? "▾" : "▸"}</span>
      </button>
      {overlay && <FixedOverlay anchor={overlay} drawer onClose={onClose}>
        <div className="playbook-drawer-head">
          <b>{pb.name_ko} · {pb.ticker} 대응책</b>
          <button type="button" className="tb-btn" onClick={onClose}>닫기</button>
        </div>
        <PlaybookDetails playbook={pb} />
      </FixedOverlay>}
      <div className="pb-notice">
        {pb.read_only_notice_ko || "읽기 전용 참고 정보 · 실제 매매는 토스 앱/WTS에서 직접 수행"}
      </div>
    </article>
  );
}

function PlaybookDetails({ playbook: pb }: { playbook: HoldingPlaybook }): JSX.Element {
  const [pageNumber, setPage] = useState(1);
  const rows: { label: string; text: string; evidence?: EvidenceHeadline }[] = [];
  function add(label: string, text: string, evidence?: EvidenceHeadline): void {
    const chars = Array.from(text);
    for (let offset = 0; offset < chars.length; offset += 66) {
      const line = chars.slice(offset, offset + 66).join("");
      rows.push({ label, text: line, evidence });
    }
  }
  add("1H 정세 영향", pb.hourly_situation_impact_ko);
  pb.action_steps_ko.forEach((text, index) => add("대응 3단계", `${index + 1}. ${text}`));
  pb.invalidation_triggers_ko.forEach((text) => add("무효화 조건", text));
  const replacement = pb.replace_candidate;
  if (replacement) {
    const confidence = replacement.confidence == null ? "" : ` · 신뢰도 ${Math.round(replacement.confidence * 100)}%`;
    add("교체 후보", `${replacement.name_ko}(${replacement.ticker}) · ${replacement.reason_ko}${confidence}`);
  }
  add("셀 근거", [...pb.risk_cells_alerting, ...pb.bullish_cells_lit]
    .map((id) => `${id} ${CELL_BY_ID.get(id)?.titleKo ?? ""}`.trim()).join(" · "));
  pb.evidence_headlines.forEach((evidence) => add("원천 뉴스 근거", evidence.title, evidence));
  const page = pageWindow(rows.length, 8, pageNumber);
  return (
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
          {rows.slice(page.rangeStart - 1, page.rangeEnd).map(({ label, text, evidence }, index, visible) => (
            <div className="pb-line" key={page.rangeStart + index}>
              {visible[index - 1]?.label !== label && <b>{label}</b>}
              {evidence ? <EvidenceItem evidence={{ ...evidence, title: text }} /> : text}
            </div>
          ))}
          <footer className="playbook-drawer-footer">
            <span>{pb.read_only_notice_ko || "읽기 전용 참고 정보 · 실제 매매는 토스 앱/WTS에서 직접 수행"}</span>
            {page.totalPages > 1 && <CompactPager {...page} label="대응책 상세 페이지" onPage={setPage} />}
          </footer>
        </div>
  );
}

/** 선택 셀 원천 근거 스트립 (최대 3건). */
export function EvidenceDrawer({ anchor, onClose, children }: {
  anchor: HTMLElement;
  onClose: () => void;
  children: ReactNode;
}): JSX.Element {
  return createPortal(<FixedOverlay anchor={anchor} drawer onClose={onClose}>{children}</FixedOverlay>, anchor.closest("dialog") ?? document.body);
}

export function EvidenceStrip(props: {
  selectedCell: string | null;
  evidence: EvidenceHeadline[];
  status?: string | null;
  onClose?: () => void;
}): JSX.Element {
  const { selectedCell, evidence, status, onClose } = props;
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
      {onClose && <button type="button" className="icon-btn" aria-label="원천 근거 닫기" onClick={onClose}>✕</button>}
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
  const [pageNumber, setPage] = useState(1);
  const page = pageWindow(props.items.length, 3, pageNumber);
  if (props.items.length === 0) return <div className="empty-hint">해당 없음</div>;
  return (
    <>
    <ul className={`delta-list tone-${props.tone}`}>
      {props.items.slice(page.rangeStart - 1, page.rangeEnd).map((d) => (
        <li key={d.cell_id} title={`${d.title_ko} · ${d.reason_ko}`}>
          <b>{d.cell_id}</b> {d.title_ko}{" "}
          <span className="delta-score">
            {(d.prev_score * 100).toFixed(0)} → {(d.curr_score * 100).toFixed(0)}
            {props.tone === "flip" && ` · 극성 ${signed(d.prev_polarity)} → ${signed(d.curr_polarity)}`}
          </span>
          {d.reason_ko ? <span className="delta-reason"> — {d.reason_ko}</span> : null}
        </li>
      ))}
    </ul>
    {page.totalPages > 1 && <CompactPager {...page} label="셀 변화 페이지" onPage={setPage} />}
    </>
  );
}

export function SituationTab(props: { situation: HourlySituationResponse | null }): JSX.Element {
  const { situation } = props;
  const [historyPageNumber, setHistoryPage] = useState(1);
  const [evidencePageNumber, setEvidencePage] = useState(1);
  const [alertPageNumber, setAlertPage] = useState(1);
  if (!situation) return <div className="empty-hint" data-testid="tab-situation">1H 정세 데이터 로딩 중…</div>;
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
  const historyPage = pageWindow(situation.history.length, 4, historyPageNumber);
  const evidencePage = pageWindow(latest.top_evidence.length, 3, evidencePageNumber);
  const alertPage = pageWindow(latest.holding_alerts_ko.length, 3, alertPageNumber);
  return (
    <div className="situation-tab" data-testid="tab-situation">
      <section className="situation-overview">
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
      <RegimeThermometer regime={latest.regime} prevRegime={latest.prev_regime} />
      {latest.summary_ko ? (
        <div className="situation-summary" data-testid="situation-summary" title={latest.summary_ko}>
          {latest.summary_ko}
        </div>
      ) : null}
      </section>

      <section className="situation-momentum">
      <div className="section-title">섹터 모멘텀</div>
      <SectorMomentumBars shifts={latest.sector_shifts} />
      </section>

      <div className="situation-deltas">
        <section><div className="section-title">신규 점등 셀</div><DeltaList items={latest.newly_lit} tone="up" /></section>
        <section><div className="section-title">약화/소등 셀</div><DeltaList items={latest.cooled_cells} tone="down" /></section>
        <section><div className="section-title">극성 반전 셀</div><DeltaList items={latest.polarity_flipped} tone="flip" /></section>
      </div>

      <section className="situation-history">
      <div className="section-title">시간별 변화 타임라인</div>
      {situation.history.length === 0 ? (
        <div className="empty-hint">이력 없음</div>
      ) : (
        <ul className="timeline" data-testid="situation-timeline">
          {situation.history.slice(historyPage.rangeStart - 1, historyPage.rangeEnd).map((h, i) => (
            <li key={i} title={h.summary_ko}>
              <span className="tl-time">{h.kst_hour_bucket || h.checked_at}</span>
              <span className={`regime-badge sm ${regimeClass(h.regime)}`}>{h.regime}</span>
              {h.regime_changed ? <span className="tl-change">변경</span> : null}
              {h.summary_ko ? <span className="tl-summary"> {h.summary_ko}</span> : null}
            </li>
          ))}
        </ul>
      )}
      {historyPage.totalPages > 1 && <CompactPager {...historyPage} label="정세 이력" onPage={setHistoryPage} />}
      </section>

      <section className="situation-evidence">
      <div className="section-title">주요 원천 헤드라인</div>
      {latest.top_evidence.length === 0 ? (
        <div className="empty-hint">원천 헤드라인 없음</div>
      ) : (
        <ul className="strip-list">
          {latest.top_evidence.slice(evidencePage.rangeStart - 1, evidencePage.rangeEnd).map((ev, i) => (
            <li key={i} title={ev.title}>
              <EvidenceItem evidence={ev} />
            </li>
          ))}
        </ul>
      )}
      {evidencePage.totalPages > 1 && <CompactPager {...evidencePage} label="정세 헤드라인" onPage={setEvidencePage} />}
      </section>

      {latest.holding_alerts_ko.length > 0 ? (
        <section className="situation-alerts">
          <div className="section-title">보유 종목 알림</div>
          <ul className="pb-steps">
            {latest.holding_alerts_ko.slice(alertPage.rangeStart - 1, alertPage.rangeEnd).map((a, i) => <li key={i} title={a}>{a}</li>)}
          </ul>
          {alertPage.totalPages > 1 && <CompactPager {...alertPage} label="정세 보유 알림" onPage={setAlertPage} />}
        </section>
      ) : null}
    </div>
  );
}

export function ScorecardTab(props: { scorecard: ScorecardResponse | null }): JSX.Element {
  const { scorecard } = props;
  const [pageNumber, setPage] = useState(1);
  if (!scorecard) {
    return <div className="empty-hint" data-testid="tab-scorecard">채점 데이터 로딩 중…</div>;
  }
  const s = scorecard.summary;
  const pending = s.total_scored === 0;
  const page = pageWindow(scorecard.daily_records.length, 5, pageNumber);
  const total = (counts: typeof s.hits) => Object.values(counts).reduce((sum, count) => sum + (count ?? 0), 0);
  return (
    <div className="table-tab scorecard-tab" data-testid="tab-scorecard">
      <div className="kpi-grid">
        <div className="kpi-card kpi-donut">
          <WinRateDonut hitRatePct={s.hit_rate_pct} hits={total(s.hits)} misses={total(s.misses)} pending={pending} />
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
          {scorecard.daily_records.slice(page.rangeStart - 1, page.rangeEnd).map((r) => (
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
      <CompactPager {...page} label="일별 채점 페이지" onPage={setPage} />
    </div>
  );
}

export function HealthTab(props: { health: ConnectorHealthResponse | null; summary?: ConnectorsSummary }): JSX.Element {
  const { health, summary } = props;
  const [catFilter, setCatFilter] = useState("ALL");
  const [tierFilter, setTierFilter] = useState("ALL");
  const [pageNumber, setPage] = useState(1);

  const errorCount = summary?.error_count ?? summary?.degraded ?? 0;
  const errorSites = [
    ...(summary?.error_sites?.map(({ site_id }) => site_id) ?? []),
    ...(summary?.error_sites_omitted ? [`외 ${summary.error_sites_omitted}곳`] : []),
  ].join(", ");
  const errorDetails = errorCount > 0 && (
    <p className="connector-errors signal-risk" title={errorSites}>
      수신 에러 {errorCount}건{errorSites && ` · ${errorSites}`}
    </p>
  );
  if (!health) return <div className="table-tab health-tab" data-testid="tab-health">
    {errorDetails}
    <div className="empty-hint">커넥터 헬스 로딩 중…</div>
  </div>;

  const cats = ["ALL", ...Array.from(new Set(health.connectors.map((c) => c.category))).sort()];
  const tiers = ["ALL", ...Array.from(new Set(health.connectors.map((c) => c.tier))).sort()];
  const rows = health.connectors.filter(
    (c) =>
      (catFilter === "ALL" || c.category === catFilter) &&
      (tierFilter === "ALL" || c.tier === tierFilter),
  );
  const page = pageWindow(rows.length, 6, pageNumber);

  return (
    <div className="table-tab health-tab" data-testid="tab-health">
      {errorDetails}
      <ConnectorStatusRibbon connectors={health.connectors} dartFailClosed={health.dart_fail_closed} />
      <div className="filter-row">
        <label>
          카테고리{" "}
          <select value={catFilter} onChange={(e) => { setCatFilter(e.target.value); setPage(1); }}>
            {cats.map((c) => <option key={c} value={c}>{c}</option>)}
          </select>
        </label>
        <label>
          티어{" "}
          <select value={tierFilter} onChange={(e) => { setTierFilter(e.target.value); setPage(1); }}>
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
          {rows.slice(page.rangeStart - 1, page.rangeEnd).map((c) => (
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
                  <span className="env-missing" title={c.missing_env_keys.join(", ")}>누락 {c.missing_env_keys.join(",")}</span>
                )}
              </td>
            </tr>
          ))}
        </tbody>
      </table>
      <CompactPager {...page} label="커넥터 페이지" onPage={setPage} />
    </div>
  );
}

const TALL_HUB = "(min-width: 1800px) and (min-height: 1366px)";
function subscribeHubSize(change: () => void): () => void {
  const media = window.matchMedia?.(TALL_HUB);
  media?.addEventListener("change", change);
  return () => media?.removeEventListener("change", change);
}

export function HoldingsStrip({ holdings, playbooks, sellAlerts = [], watchAlert, onReviewSell, onOpen }: Pick<HoldingsTabProps,
  "holdings" | "playbooks" | "sellAlerts" | "watchAlert" | "onReviewSell"> & { onOpen: () => void }): JSX.Element {
  const tall = useSyncExternalStore(subscribeHubSize, () => window.matchMedia?.(TALL_HUB).matches ?? false);
  const levels = ["NONE", "WATCH", "WARN", "ALERT", "ROTATE"];
  const urgencies = ["LOW", "MEDIUM", "HIGH", "CRITICAL"];
  const rows = holdings.filter((holding) => holding.active).map((holding) => {
    const kind = holding.kind ?? "HOLDING";
    const book = playbooks.find((pb) => pb.holding_id === holding.id) ??
      playbooks.find((pb) => !pb.holding_id && pb.ticker === holding.ticker && pb.kind === kind);
    const alert = kind === "HOLDING" ? sellAlerts.find((item) => item.ticker === holding.ticker) : undefined;
    const level = Math.max(0, ...[holding.alert_level, book?.alert_level, alert?.alert_level,
      watchAlert?.ticker === holding.ticker ? watchAlert.level : undefined].map((value) => levels.indexOf(value ?? "")));
    const urgency = Math.max(urgencies.indexOf(book?.urgency ?? ""), urgencies.indexOf(alert?.urgency ?? ""));
    return { holding, kind, book, alert, level, urgency };
  }).sort((a, b) => b.level - a.level || b.urgency - a.urgency || Number(b.holding.is_focus) - Number(a.holding.is_focus) ||
    a.holding.ticker.localeCompare(b.holding.ticker) || a.holding.id.localeCompare(b.holding.id));
  const visible = rows.slice(0, tall ? 4 : 2);
  const alerts = rows.filter((r) => r.level > 0 || r.urgency >= 2);
  const watchCount = rows.filter((r) => r.kind === "WATCH").length;
  const notice = visible.find((r) => r.book?.read_only_notice_ko)?.book?.read_only_notice_ko;
  return <section className="holdings-strip" aria-label="보유종목 감시" data-testid="holdings-playbook-strip" data-flow-mask="text"
    data-total={rows.length} data-visible={visible.length} data-alert-total={alerts.length}>
    <header><strong>보유 {rows.length - watchCount} · 감시 {watchCount}</strong>
      <span>경보 {alerts.length} · 표시 외 {alerts.filter((row) => !visible.includes(row)).length}</span>
      {watchAlert && <b title={watchAlert.message_ko ?? undefined}>{watchAlert.ticker} {watchAlert.level}</b>}
      <button type="button" data-testid="holdings-details" onClick={onOpen}>관리·전체</button></header>
    {!rows.length && <div className="holding-empty">등록 종목 없음</div>}
    {visible.map(({ holding, kind, book, level, alert }) => <div key={holding.id} data-testid="holding-watch-row" data-holding-id={holding.id}>
      <strong>{holding.name_ko} <small>{kind === "WATCH" ? "감시" : "보유"}</small></strong>
      <span>{(alert?.pnl_pct ?? book?.pnl_pct)?.toFixed(2) ?? "—"}%</span>
      <span>{levels[level]} · {actionLabelKo(alert?.action ?? book?.action ?? "관찰")}</span>
      <span>손절 {won(alert?.stop_loss_ref ?? book?.stop_loss_ref)}</span>
      {kind === "HOLDING" && book?.kind === "HOLDING" && <button type="button" onClick={() => onReviewSell(holding.ticker)}>수동 매도 검토</button>}
    </div>)}
    <footer title={notice}>{notice || "읽기 전용 · 보유종목 대응책"}</footer>
  </section>;
}

export function BreakingStrip({ flashes, cells, onTrace, onOpen }: {
  flashes?: readonly BreakingFlashVerdict[];
  cells: ReadonlyMap<string, CellView>;
  onTrace: (flash: BreakingFlashVerdict, stock: FlashStockSelection, ids: string[]) => void;
  onOpen: () => void;
}): JSX.Element {
  return <section className="breaking-strip" data-testid="breaking-news-strip" data-flow-mask="text" aria-label="속보 데스크">
    {(["buy", "avoid"] as const).map((side) => {
      const seen = new Set<string>();
      const rows = [...(flashes ?? [])].flatMap((flash) =>
        (side === "buy" ? flash.buy_candidates : flash.sell_avoid_candidates).flatMap((stock) => {
          const ids = verifiedFlashCells(flash, stock.matched_cells.length ? stock.matched_cells : flash.matched_cells, cells);
          if (!ids.length || (side === "buy" && (stock.is_mine || ids.some((id) => CELL_BY_ID.get(id)?.isMineShield)))) return [];
          return [{ flash, stock, ids }];
        })).sort((a, b) => b.flash.published_at.localeCompare(a.flash.published_at) || b.flash.quality_score - a.flash.quality_score ||
          a.flash.flash_id.localeCompare(b.flash.flash_id) || a.stock.ticker.localeCompare(b.stock.ticker))
        .filter(({ flash, stock }) => {
          const key = JSON.stringify([flash.url || flash.title, stock.ticker]);
          if (seen.has(key)) return false;
          seen.add(key);
          return true;
        });
      const first = rows[0];
      return <div data-testid={"breaking-" + side} key={side} data-count={rows.length}>
        <button type="button" onClick={onOpen}><strong>{side === "buy" ? "매수 관찰" : "회피·매도 경계"}</strong>
          <small>{first && new Date(first.flash.published_at).toLocaleTimeString("ko-KR", { timeZone: "Asia/Seoul", hour: "2-digit", minute: "2-digit", hour12: false })} · {rows.length}건</small></button>
        {first ? <button type="button" title={first.flash.title} onClick={() => onTrace(first.flash, first.stock, first.ids)}>
          {first.stock.name_ko} · {first.stock.action === "SELL_HELD" ? "매도 검토" : side === "buy" ? "관찰" : "진입 경계"}
          <small className="flash-source">{first.flash.title}</small></button> : <span>{side === "buy" ? "매수 속보 없음" : "회피 속보 없음"}</span>}
      </div>;
    })}
  </section>;
}

export function HubDetails({ title, children, onClose }: { title: string; children: ReactNode; onClose: () => void }): JSX.Element {
  const panel = useRef<HTMLDialogElement>(null);
  useLayoutEffect(() => {
    const dialog = panel.current;
    const previous = document.activeElement;
    if (typeof dialog?.showModal === "function") dialog.showModal();
    else dialog?.setAttribute("open", "");
    dialog?.querySelector("button")?.focus({ preventScroll: true });
    return () => {
      if (dialog?.open && typeof dialog.close === "function") dialog.close();
      if (previous instanceof HTMLElement && previous.isConnected) previous.focus({ preventScroll: true });
    };
  }, []);
  return createPortal(<dialog ref={panel} className="hub-details" aria-label={title} aria-modal="true"
    onCancel={(event) => { event.preventDefault(); event.stopPropagation(); onClose(); }}
    onKeyDown={(event) => { if (event.key === "Escape" && !event.defaultPrevented) onClose(); }}>
    <header><h2>{title}</h2><button type="button" onClick={onClose}>닫기</button></header>{children}
  </dialog>, document.body);
}
