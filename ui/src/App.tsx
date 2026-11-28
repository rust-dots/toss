/**
 * 아부지 조종석 메인 앱 — 10×10 방사형 히트맵 + 중앙 허브 + 흐름선 캔버스.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiClient, kstClock, kstDateToday, phaseFromKstClock } from "./api/client";
import {
  demoCellEvidence,
  demoConnectorsFallback,
  demoHoldingPlaybooks,
  demoHourlySituation,
  demoPicksFallback,
  demoScorecardFallback,
  demoSnapshot,
  demoTick,
  demoTraceFallback,
} from "./api/demo";
import type {
  CellView,
  ConnectorHealthResponse,
  EvidenceHeadline,
  HoldingPlaybook,
  HourlySituationResponse,
  PicksResponse,
  ScorecardResponse,
  SnapshotResponse,
  TraceResponse,
  WatchlistHoldingView,
} from "./api/types";
import {
  CELL_CATALOG,
  HUB_TABS,
  PHASE_LABEL_KO,
  SHADOW_SCENARIOS,
  WINDOWS,
  nextPinWeight,
} from "./data/cells";
import type { HubTab } from "./components/HubTabs";
import { CockpitTab, HealthTab, ScorecardTab, SituationTab } from "./components/HubTabs";
import { FlowCanvas, type FlowArc } from "./components/FlowCanvas";
import { RadialWindow } from "./components/RadialWindow";
import type { ShadowScenario } from "./data/cells";

const client = new ApiClient();

/** 평시(!traceMode) 대기 흐름선 최대 표시 수 — 중앙 픽 텍스트 가독성 보호. */
const MAX_IDLE_ARCS = 8;

export default function App(): JSX.Element {
  // ── 데이터 상태 ──
  const [cells, setCells] = useState<Map<string, CellView>>(new Map());
  const [picks, setPicks] = useState<PicksResponse["picks"]>([]);
  const [holdings, setHoldings] = useState<WatchlistHoldingView[]>([]);
  const [scorecard, setScorecard] = useState<ScorecardResponse | null>(null);
  const [health, setHealth] = useState<ConnectorHealthResponse | null>(null);
  const [trace, setTrace] = useState<TraceResponse | null>(null);
  const [situation, setSituation] = useState<HourlySituationResponse | null>(null);
  const [playbooks, setPlaybooks] = useState<HoldingPlaybook[]>([]);
  const [selectedCell, setSelectedCell] = useState<string | null>(null);
  const [cellEvidence, setCellEvidence] = useState<EvidenceHeadline[]>([]);
  const [hourlyChecking, setHourlyChecking] = useState(false);
  const [liveItemsIngested, setLiveItemsIngested] = useState<number | null>(null);
  const [avgQuality, setAvgQuality] = useState<number | null>(null);
  const [transport, setTransport] = useState<"tauri" | "rest" | "offline">(
    () => (typeof window !== "undefined" && "__TAURI_INTERNALS__" in window ? "tauri" : "rest"),
  );
  const [offline, setOffline] = useState(true);

  // ── UI 상태 ──
  const [tab, setTab] = useState<HubTab>("cockpit");
  const [scenario, setScenario] = useState<string>("normal");
  const [shadowRunning, setShadowRunning] = useState(false);
  const [traceMode, setTraceMode] = useState(false);
  const [pins, setPins] = useState<Map<string, number>>(new Map());
  const [tickSeq, setTickSeq] = useState(0);
  const [kstClock_, setKstClock_] = useState(() => kstClock(Date.now()));
  const [rotateAlert, setRotateAlert] = useState<string | null>(null);
  const [dartFailClosed, setDartFailClosed] = useState(false);
  const [dartFreshSec, setDartFreshSec] = useState<number | null>(null);
  const [focusTicker, setFocusTicker] = useState<string | null>(null);

  const scenarioRef = useRef(scenario);
  scenarioRef.current = scenario;

  // ── 초기 스냅샷 로드 ──
  useEffect(() => {
    let disposed = false;
    (async () => {
      try {
        const snap = await client.getInitialSnapshot();
        if (disposed) return;
        applySnapshot(snap, false);
      } catch {
        if (disposed) return;
        // 오프라인 데모 폴백
        setTransport("offline");
        applySnapshot(demoSnapshot(scenarioRef.current as ShadowScenario, new Map()), true);
      }
    })();
    return () => {
      disposed = true;
    };
  }, []);

  function applySnapshot(snap: SnapshotResponse, isDemo: boolean): void {
    const map = new Map<string, CellView>();
    for (const c of snap.cells) map.set(c.cell_id, c);
    setCells(map);
    setPicks(snap.picks ?? []);
    setHoldings(snap.holdings ?? []);
    setDartFailClosed(snap.dart_fail_closed);
    setDartFreshSec(snap.dart_fresh_sec);
    setOffline(isDemo);
    // Wave 4: 스냅샷에 실려온 품질 요약 · 플레이북 병합 (optional)
    if (snap.live_items_ingested != null) setLiveItemsIngested(snap.live_items_ingested);
    if (snap.quality_summary) setAvgQuality(snap.quality_summary.avg_score);
    if (snap.playbooks && snap.playbooks.length > 0) setPlaybooks(snap.playbooks);
  }

  // ── 1H 정세 · 플레이북 로드 (오프라인이면 데모 폴백) ──
  const loadSituationData = useCallback(async (fallbackScenario: ShadowScenario): Promise<void> => {
    try {
      const s = await client.getHourlySituation();
      setSituation(s);
      if (!s.latest) {
        setSituation(demoHourlySituation(fallbackScenario));
      }
    } catch {
      setSituation(demoHourlySituation(fallbackScenario));
    }
    try {
      const pb = await client.getHoldingPlaybooks();
      setPlaybooks(pb);
    } catch {
      setPlaybooks(demoHoldingPlaybooks());
    }
  }, []);

  useEffect(() => {
    void loadSituationData(scenarioRef.current as ShadowScenario);
  }, [loadSituationData, offline]);

  // ── 실시간 틱 구독 (Tauri cockpit:tick | WS /ws 폴백) ──
  useEffect(() => {
    const unsub = client.subscribeTick(
      (tick) => {
        setTickSeq(tick.tick_seq);
        setCells((prev) => client.mergeDirtyCells(prev, tick));
        if (tick.watchlist_alert) {
          setRotateAlert(
            `${tick.watchlist_alert.ticker} — ${tick.watchlist_alert.message_ko ?? ""}`,
          );
        }
      },
      () => setOffline(true),
    );
    return unsub;
  }, []);

  // ── KST 시계 (1초) + 페이즈 추정 ──
  useEffect(() => {
    const iv = setInterval(() => {
      const now = Date.now();
      setKstClock_(kstClock(now));
    }, 1000);
    return () => clearInterval(iv);
  }, []);

  // ── 오프라인 데모 틱 (2초) ──
  useEffect(() => {
    if (!offline) return;
    let seq = tickSeq;
    const iv = setInterval(() => {
      seq += 1;
      const t = demoTick(seq, scenarioRef.current as ShadowScenario, phaseFromKstClock(kstClock(Date.now())));
      setTickSeq(seq);
      setCells((prev) => client.mergeDirtyCells(prev, t));
    }, 2000);
    return () => clearInterval(iv);
  }, [offline, tickSeq, scenario]);

  // ── 탭 데이터 로드 ──
  useEffect(() => {
    let disposed = false;
    (async () => {
      try {
        if (tab === "scorecard") {
          const s = await client.getForwardScorecard();
          if (!disposed) setScorecard(s);
        } else if (tab === "health") {
          const h = await client.getConnectorHealth();
          if (!disposed) setHealth(h);
        }
      } catch {
        if (!disposed) {
          if (tab === "scorecard") setScorecard(demoScorecardFallback());
          if (tab === "health") setHealth(demoConnectorsFallback());
        }
      }
    })();
    return () => {
      disposed = true;
    };
  }, [tab, offline]);

  // ── 셀 클릭: w_pin 순환 (1.0 → 2.0 → 0.0 → 1.0) + 선택 셀 근거 로드 ──
  const handleCellClick = useCallback((cellId: string): void => {
    setPins((prev) => {
      const cur = prev.get(cellId) ?? 1.0;
      const next = nextPinWeight(cur);
      const nextMap = new Map(prev);
      nextMap.set(cellId, next);
      // 낙관적 갱신 + 백엔드 반영 (실패해도 UI 유지)
      client
        .setCellPin(cellId, next)
        .then((r) => {
          if (r.recalculated_picks_count > 0 && !offline) {
            void refreshPicks();
          }
        })
        .catch(() => undefined);
      return nextMap;
    });
    setSelectedCell(cellId);
    setCellEvidence([]);
    client
      .getCellEvidence(cellId)
      .then((ev) => setCellEvidence(ev))
      .catch(() => setCellEvidence(demoCellEvidence(cellId)));
  }, [offline]);

  async function refreshPicks(): Promise<void> {
    try {
      const p = await client.getRecommendedPicks(kstDateToday());
      setPicks(p.picks);
    } catch {
      setPicks(demoPicksFallback(scenarioRef.current as ShadowScenario));
    }
  }

  // ── TRACE FLOW: 픽 1순위 원인 셀 역추적 ──
  const toggleTrace = useCallback(async () => {
    if (traceMode) {
      setTraceMode(false);
      setTrace(null);
      return;
    }
    const target = picks[0]?.ticker;
    if (!target) {
      setTraceMode(true);
      return;
    }
    try {
      const t = await client.traceTicker(target);
      setTrace(t);
    } catch {
      setTrace(demoTraceFallback(scenarioRef.current as ShadowScenario, target));
    }
    setTraceMode(true);
  }, [traceMode, picks]);

  const traceLitCells = useMemo(() => {
    const set = new Set<string>();
    if (!traceMode) return set;
    for (const c of trace?.cause_cells ?? picks[0]?.cause_cells ?? []) set.add(c);
    return set;
  }, [traceMode, trace, picks]);

  const riskCells = useMemo(() => {
    const set = new Set<string>();
    for (const h of holdings) {
      if (h.is_focus || focusTicker === h.ticker) {
        for (const c of h.risk_cells) set.add(c);
      }
    }
    if (trace?.risk_cells) for (const c of trace.risk_cells) set.add(c);
    return set;
  }, [holdings, focusTicker, trace]);

  // ── 흐름선 아크 계산 ──
  const arcs = useMemo<FlowArc[]>(() => {
    const out: FlowArc[] = [];
    for (const c of cells.values()) {
      if (!c.active) continue;
      if (traceMode && traceLitCells.size > 0 && !traceLitCells.has(c.cell_id)) continue;
      out.push({
        fromCellId: c.cell_id,
        weight: c.u,
        speedMs: Math.max(400, 1800 - c.v5m * 220),
        polarity: c.polarity,
        trace: traceMode && traceLitCells.has(c.cell_id),
      });
    }
    if (!traceMode && out.length > MAX_IDLE_ARCS) {
      // 평시 대기 모드: 과도한 점선이 중앙 픽 텍스트를 덮지 않게 상위 N개만 표시
      // (attention_score 내림차순, 동점 시 u 내림차순, 다음 cell_id 오름차순)
      out.sort((a, b) => {
        const ca = cells.get(a.fromCellId);
        const cb = cells.get(b.fromCellId);
        const sa = ca?.attention_score ?? 0;
        const sb = cb?.attention_score ?? 0;
        if (sa !== sb) return sb - sa;
        const ua = ca?.u ?? 0;
        const ub = cb?.u ?? 0;
        if (ua !== ub) return ub - ua;
        return a.fromCellId < b.fromCellId ? -1 : a.fromCellId > b.fromCellId ? 1 : 0;
      });
      out.length = MAX_IDLE_ARCS;
    }
    // TRACE 모드 아크가 역방향으로 명확히 보이도록 앞에 배치
    return out.sort((a, b) => Number(b.trace ?? false) - Number(a.trace ?? false));
  }, [cells, traceMode, traceLitCells]);

  // ── Shadow 사이클 실행 ──
  const runShadowCycle = useCallback(async () => {
    setShadowRunning(true);
    try {
      const r = await client.triggerShadowCycle(scenario === "normal" ? undefined : scenario);
      setTickSeq((s) => s + 1);
      void refreshPicks();
      if (r.picks_count > 0) setOffline(false);
    } catch {
      // 오프라인 데모: 시나리오 전환만 시각 반영
      setCells(new Map(demoSnapshot(scenario as ShadowScenario, pins).cells.map((c) => [c.cell_id, c])));
      setPicks(demoPicksFallback(scenario as ShadowScenario));
    } finally {
      setTimeout(() => setShadowRunning(false), 600);
    }
  }, [scenario, pins]);

  // ── [1H 정세 체크] — trigger_hourly_check 후 정세·플레이북 즉시 갱신 ──
  const runHourlyCheck = useCallback(async () => {
    setHourlyChecking(true);
    try {
      const r = await client.triggerHourlyCheck();
      if (r.situation) {
        setSituation({ ok: true, latest: r.situation, history: [] });
      } else {
        try {
          const s = await client.getHourlySituation();
          setSituation(s.latest ? s : demoHourlySituation(scenario as ShadowScenario));
        } catch {
          setSituation(demoHourlySituation(scenario as ShadowScenario));
        }
      }
    } catch {
      setSituation(demoHourlySituation(scenario as ShadowScenario));
    }
    try {
      const pb = await client.getHoldingPlaybooks();
      setPlaybooks(pb);
    } catch {
      setPlaybooks(demoHoldingPlaybooks());
    }
    setTimeout(() => setHourlyChecking(false), 400);
  }, [scenario]);

  // ── [매수 기록] — 토스 앱/WTS 체결의 수동 기록 (주문 기능 없음, 읽기 전용 등록) ──
  const recordPurchase = useCallback(
    (ticker: string, nameKo: string, avgPrice: number | null, quantity: number | null) => {
      client
        .upsertWatchlistHolding({
          ticker,
          name_ko: nameKo,
          kind: "HOLDING",
          avg_price: avgPrice ?? undefined,
          quantity: quantity ?? undefined,
        })
        .then((r) => {
          setHoldings((prev) => [
            ...prev.filter((h) => h.ticker !== r.ticker),
            {
              id: r.id,
              ticker: r.ticker,
              name_ko: nameKo,
              is_focus: false,
              active: true,
              risk_cells: r.risk_cells,
              alert_level: r.alert_level,
              alert_message_ko: null,
            },
          ]);
          // 보유가 바뀌었으니 플레이북 재조회 (실패해도 데모 유지)
          client
            .getHoldingPlaybooks()
            .then((pb) => setPlaybooks(pb))
            .catch(() => setPlaybooks(demoHoldingPlaybooks()));
        })
        .catch(() => {
          // 오프라인 데모: 로컬 추가
          setHoldings((prev) => [
            ...prev.filter((h) => h.ticker !== ticker),
            {
              id: `demo-${ticker}`,
              ticker,
              name_ko: nameKo,
              is_focus: false,
              active: true,
              risk_cells: [],
              alert_level: "NONE",
              alert_message_ko: null,
            },
          ]);
          setPlaybooks(demoHoldingPlaybooks());
        });
    },
    [],
  );

  // ── 감시 종목 ──
  const addHolding = useCallback(
    (ticker: string, nameKo: string) => {
      client
        .upsertWatchlistHolding({ ticker, name_ko: nameKo })
        .then((r) => {
          setHoldings((prev) => [
            ...prev.filter((h) => h.ticker !== r.ticker),
            {
              id: r.id,
              ticker: r.ticker,
              name_ko: nameKo,
              is_focus: false,
              active: true,
              risk_cells: r.risk_cells,
              alert_level: r.alert_level,
              alert_message_ko: null,
            },
          ]);
        })
        .catch(() => {
          // 오프라인 데모: 로컬 추가
          setHoldings((prev) => [
            ...prev,
            {
              id: `demo-${ticker}`,
              ticker,
              name_ko: nameKo,
              is_focus: false,
              active: true,
              risk_cells: [],
              alert_level: "NONE",
              alert_message_ko: null,
            },
          ]);
        });
    },
    [],
  );

  const removeHolding = useCallback((id: string) => {
    client
      .removeWatchlistHolding(id)
      .then(() => setHoldings((prev) => prev.filter((h) => h.id !== id)))
      .catch(() => setHoldings((prev) => prev.filter((h) => h.id !== id)));
  }, []);

  const setFocus = useCallback(
    (ticker: string) => {
      setFocusTicker(ticker);
      client
        .setFocusHolding(ticker)
        .then((r) => {
          setHoldings((prev) =>
            prev.map((h) => (h.ticker === r.ticker ? { ...h, is_focus: true, risk_cells: r.risk_cells } : h)),
          );
        })
        .catch(() => {
          setHoldings((prev) => prev.map((h) => ({ ...h, is_focus: h.ticker === ticker })));
        });
    },
    [],
  );

  // ── 렌더 ──
  const phase = phaseFromKstClock(kstClock_);
  const phaseLabel = offline
    ? PHASE_LABEL_KO[phase]
    : PHASE_LABEL_KO[phase] ?? phase;

  return (
    <div className="radial-root" data-testid="radial-root">
      {/* 상단 상태바 */}
      <header className="top-bar" data-testid="top-bar">
        <span className="tb-item" data-testid="kst-clock">{kstClock_} KST</span>
        <span className="tb-item" data-testid="phase-badge">{phaseLabel}</span>
        <span className="tb-item" title="Open DART 60초 Fail-Closed 신선도">
          <span className={`dart-dot${dartFailClosed || (dartFreshSec !== null && dartFreshSec > 60) ? " stale" : ""}`} />
          DART {dartFailClosed ? "FAIL-CLOSED" : `${dartFreshSec ?? "—"}s`}
        </span>
        <span className={`tb-badge ${offline ? "offline" : transport === "tauri" ? "shadow" : "shadow"}`}>
          {offline ? "OFFLINE DEMO (읽기 전용)" : transport === "tauri" ? "LIVE" : "SHADOW"}
        </span>
        {liveItemsIngested != null || avgQuality != null ? (
          <span
            className="tb-badge quality-stat"
            data-testid="quality-stat"
            title="수집된 실시간 원천 건수와 평균 정보 품질 점수"
          >
            실시간 원천 {liveItemsIngested ?? 0}건 · 품질 {avgQuality != null ? Math.round(avgQuality) : "—"}점
          </span>
        ) : null}
        <span className="tb-item">
          <button
            type="button"
            className={`tb-btn${hourlyChecking ? " running" : ""}`}
            onClick={() => void runHourlyCheck()}
            disabled={hourlyChecking}
            data-testid="hourly-check"
          >
            {hourlyChecking ? "체크 중…" : "[1H 정세 체크]"}
          </button>
        </span>
        <span className="tb-item" style={{ marginLeft: "auto" }}>
          <select
            className="tb-select"
            value={scenario}
            onChange={(e) => setScenario(e.target.value)}
            aria-label="Shadow 시나리오 선택"
          >
            {SHADOW_SCENARIOS.map((s) => (
              <option key={s} value={s}>{s}</option>
            ))}
          </select>
          <button
            type="button"
            className={`tb-btn${shadowRunning ? " running" : ""}`}
            onClick={runShadowCycle}
            disabled={shadowRunning}
            data-testid="shadow-run"
          >
            {shadowRunning ? "실행 중…" : "[Shadow 사이클 실행]"}
          </button>
        </span>
      </header>

      {/* 단일 canvas 흐름선 오버레이 */}
      <FlowCanvas arcs={tab === "cockpit" ? arcs : []} />

      {/* 외곽 10개 창 */}
      {WINDOWS.map((w) => (
        <RadialWindow
          key={w.windowId}
          windowId={w.windowId}
          titleKo={w.titleKo}
          gridArea={w.gridArea}
          cells={CELL_CATALOG.filter((c) => c.windowId === w.windowId)}
          cellState={cells}
          pins={pins}
          riskCells={riskCells}
          traceLitCells={traceLitCells}
          traceMode={traceMode}
          onCellClick={handleCellClick}
          onCellHover={() => undefined}
        />
      ))}

      {/* 중앙 허브 */}
      <section className="center-hub" data-testid="center-hub" data-hub-anchor>
        <nav className="hub-tabs" role="tablist">
          {HUB_TABS.map((t) => (
            <button
              key={t.id}
              type="button"
              role="tab"
              aria-selected={tab === t.id}
              className={`hub-tab${tab === t.id ? " active" : ""}`}
              onClick={() => setTab(t.id)}
              data-testid={`hub-tab-${t.id}`}
            >
              {t.labelKo}
            </button>
          ))}
        </nav>
        <div className="hub-body">
          {tab === "cockpit" && (
            <CockpitTab
              picks={picks}
              traceMode={traceMode}
              onToggleTrace={() => void toggleTrace()}
              holdings={holdings}
              onAddHolding={addHolding}
              onRecordPurchase={recordPurchase}
              onRemoveHolding={removeHolding}
              onSetFocus={setFocus}
              rotateAlert={rotateAlert}
              offline={offline}
              playbooks={playbooks}
              selectedCell={selectedCell}
              cellEvidence={cellEvidence}
            />
          )}
          {tab === "situation" && <SituationTab situation={situation} />}
          {tab === "scorecard" && <ScorecardTab scorecard={scorecard} />}
          {tab === "health" && <HealthTab health={health} />}
        </div>
      </section>
    </div>
  );
}
