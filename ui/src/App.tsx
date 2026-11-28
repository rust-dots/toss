/**
 * 아부지 조종석 메인 앱 — 10×10 방사형 히트맵 + 중앙 허브 + 흐름선 캔버스.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiClient, deriveJarvisBriefing, kstClock, kstDateToday, kstDayOfWeek, normalizeCell, normalizeMarketPhase, phaseFromKstClock } from "./api/client";
import {
  demoConnectorsFallback,
  demoHoldingPlaybooks,
  demoHourlySituation,
  demoPicksFallback,
  demoScorecardFallback,
  demoSectorDesk,
  demoSnapshot,
  demoTick,
} from "./api/demo";
import type {
  BreakingFlashVerdict,
  CellView,
  ConnectorHealthResponse,
  ConnectorsSummary,
  EvidenceHeadline,
  FlashStockSelection,
  HoldingInput,
  HoldingPlaybook,
  HourlySituationResponse,
  JarvisCommandBriefing,
  MarketDataMode,
  PicksResponse,
  PromisingSectorDeskReport,
  ScorecardResponse,
  SessionOrder,
  SnapshotResponse,
  TickMessage,
  TraceResponse,
  WatchlistHoldingView,
  WindowHealthSummary,
} from "./api/types";
import {
  CELL_BY_ID,
  CELL_CATALOG,
  HUB_TABS,
  PHASE_LABEL_KO,
  SHADOW_SCENARIOS,
  WINDOWS,
  nextPinWeight,
} from "./data/cells";
import { BreakingTab, CockpitTab, flashTraceKey, HealthTab, ScorecardTab, SituationTab } from "./components/HubTabs";
import { FlowCanvas, type FlowArc } from "./components/FlowCanvas";
import { JarvisCommandBar, type JarvisDecisionModel } from "./components/JarvisCommandBar";
import { RadialWindow } from "./components/RadialWindow";
import type { HubTabId, MarketPhase, ShadowScenario } from "./data/cells";

const client = new ApiClient();

/** 평시(!traceMode) 대기 흐름선 최대 표시 수 — 중앙 픽 텍스트 가독성 보호. */
const MAX_IDLE_ARCS = 16;
const BURST_MS = 1200;
const CONNECTOR_POLL_MS = 2000;
const BREAKING_POLL_MS = 15_000;
const SITUATION_POLL_MS = 60_000;
const RECOVERY_MIN_MS = 3000;
const RECOVERY_MAX_MS = 12000;

type JarvisPayload = Pick<SnapshotResponse, "jarvis_briefing" | "breaking_flashes">;
type JarvisRevision = { briefing: number; flashes: number };

const MARKET_MODE_LABEL: Record<MarketDataMode, string> = {
  LIVE_TOSS: "C10 호가 · LIVE",
  PUBLIC_DELAYED: "C10 호가 · PUBLIC 시세",
  PUBLIC_KRX: "C10 호가 · PUBLIC 시세",
  SHADOW: "C10 호가 · SHADOW",
};

const WEB_WINDOWS = WINDOWS.filter(({ windowId }) => windowId !== "C10");

function dataIntegrity(offline: boolean, summary: ConnectorsSummary | undefined) {
  if (offline) return { tone: "error", text: "✖ 수신 끊김 · 확인" };
  if (!summary?.by_window) return { tone: "neutral", text: "○ 수신 상태 확인 중" };
  const errorCount = summary.error_count ?? summary.degraded;
  let runnable = 0;
  let verified = 0;
  for (const { windowId } of WEB_WINDOWS) {
    const row = summary.by_window[windowId];
    if (!row) continue;
    runnable += row.total - row.waiting_key;
    verified += row.verified_live_ok;
  }
  if (errorCount > 0) {
    return {
      tone: "error",
      text: `✖ 수신 에러 ${errorCount}건 · 확인`,
      title: runnable > 0 ? `정상 ${verified}/${runnable}` : undefined,
    };
  }
  if (runnable > 0 && verified === runnable && errorCount === 0) {
    return { tone: "verified", text: `● 수신 무결점 · 에러 0건 (실증 ${verified}/${runnable} 정상)` };
  }
  return { tone: "neutral", text: `○ 초기 수신 대기 · 에러 0건 (실증 ${verified}/${runnable})` };
}

interface WindowTelemetry {
  windowHealth?: WindowHealthSummary;
  quoteMode?: MarketDataMode;
  burstCells: ReadonlySet<string>;
}

function errorMessage(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function tickStateKey(tick: TickMessage): string {
  return JSON.stringify([
    tick.picks_revision, tick.picks_ref, tick.picks_count, tick.market_data_mode,
    tick.kst_phase, tick.dart_fail_closed, tick.dart_fresh, tick.ingested_count, tick.watchlist_alert,
  ]);
}

export default function App(): JSX.Element {
  const [cells, setCells] = useState<Map<string, CellView>>(new Map());
  const [picks, setPicks] = useState<PicksResponse["picks"]>([]);
  const [holdings, setHoldings] = useState<WatchlistHoldingView[]>([]);
  const [scorecard, setScorecard] = useState<ScorecardResponse | null>(null);
  const [health, setHealth] = useState<ConnectorHealthResponse | null>(null);
  const [connectorSummary, setConnectorSummary] = useState<ConnectorsSummary>();
  const [trace, setTrace] = useState<TraceResponse | null>(null);
  const [traceTicker, setTraceTicker] = useState<string | null>(null);
  const [traceError, setTraceError] = useState<string | null>(null);
  const [activeFlashTrace, setActiveFlashTrace] = useState<string | null>(null);
  const [jarvisBriefing, setJarvisBriefing] = useState<JarvisCommandBriefing>();
  const [breakingFlashes, setBreakingFlashes] = useState<BreakingFlashVerdict[]>();
  const [flashesOnStream, setFlashesOnStream] = useState(false);
  const [situation, setSituation] = useState<HourlySituationResponse | null>(null);
  const [playbooks, setPlaybooks] = useState<HoldingPlaybook[]>([]);
  const [sectorDesk, setSectorDesk] = useState<PromisingSectorDeskReport>();
  const [selectedSectorId, setSelectedSectorId] = useState<string>();
  const [sectorStatus, setSectorStatus] = useState<string>();
  const [sessionOrders, setSessionOrders] = useState<SessionOrder[]>([]);
  const sessionLedger = useRef({ pending: false, uncertain: new Set<string>() });
  const [selectedCell, setSelectedCell] = useState<string | null>(null);
  const [cellEvidence, setCellEvidence] = useState<EvidenceHeadline[]>([]);
  const [evidenceStatus, setEvidenceStatus] = useState<string | null>(null);
  const [pinError, setPinError] = useState<string | null>(null);
  const [holdingError, setHoldingError] = useState<string | null>(null);
  const [hourlyError, setHourlyError] = useState<string | null>(null);
  const [tabError, setTabError] = useState<string | null>(null);
  const [hourlyChecking, setHourlyChecking] = useState(false);
  const [liveItemsIngested, setLiveItemsIngested] = useState<number | null>(null);
  const [avgQuality, setAvgQuality] = useState<number | null>(null);
  const [offline, setOffline] = useState(false);
  const [demo, setDemo] = useState(false);
  const [marketMode, setMarketMode] = useState<MarketDataMode>();
  const [serverPhase, setServerPhase] = useState<MarketPhase>();

  const [tab, setTab] = useState<HubTabId>("cockpit");
  const [playbookFocusRequest, setPlaybookFocusRequest] = useState(0);
  const [scenario, setScenario] = useState<string>("normal");
  const [shadowRunning, setShadowRunning] = useState(false);
  const [tickSeq, setTickSeq] = useState(0);
  const [clockTime, setClockTime] = useState(Date.now);
  const [watchAlert, setWatchAlert] = useState<TickMessage["watchlist_alert"]>(null);
  const [pickFocusRisk, setPickFocusRisk] = useState<string[]>([]);
  const [dartFailClosed, setDartFailClosed] = useState<boolean | null>(null);
  const [dartFresh, setDartFresh] = useState<boolean>();
  const [dartFreshSec, setDartFreshSec] = useState<number | null>(null);
  const [holdingBusy, setHoldingBusy] = useState(false);

  const scenarioRef = useRef(scenario);
  scenarioRef.current = scenario;
  const connectedRef = useRef(false);
  const demoRef = useRef(false);
  const snapshotRecovered = useRef(false);
  const refreshKey = useRef<string>();
  const evidenceRequest = useRef(0);
  const focusSectorChip = useRef<string>();
  const traceRequest = useRef(0);
  const picksRequest = useRef(0);
  const playbooksRequest = useRef(0);
  const situationRequest = useRef(0);
  const pinPending = useRef(new Set<string>());
  const holdingPending = useRef(false);
  const playbookHeading = useRef<HTMLHeadingElement>(null);
  const pendingPlaybookFocus = useRef(0);
  const briefingOnStream = useRef(false);
  const jarvisRevision = useRef<JarvisRevision>({ briefing: 0, flashes: 0 });
  const connectorRevision = useRef(0);
  const burstAtRef = useRef(new Map<string, number>());

  const recordBursts = useCallback((dirtyCells: TickMessage["dirty_cells"]): void => {
    const now = Date.now();
    const arrivals = burstAtRef.current;
    for (const [id, arrival] of arrivals) {
      if (now - arrival >= BURST_MS) arrivals.delete(id);
    }
    for (const dirty of dirtyCells) {
      const id = typeof dirty === "string" ? dirty : dirty.cell_id;
      if (typeof id === "string" && CELL_BY_ID.has(id)) arrivals.set(id, now);
    }
  }, []);

  const applyJarvisPayload = useCallback((payload: JarvisPayload, since = jarvisRevision.current): void => {
    const current = jarvisRevision.current;
    if (payload.jarvis_briefing && since.briefing === current.briefing) {
      jarvisRevision.current = { ...jarvisRevision.current, briefing: current.briefing + 1 };
      setJarvisBriefing(payload.jarvis_briefing);
    }
    if (payload.breaking_flashes !== undefined && since.flashes === current.flashes) {
      jarvisRevision.current = { ...jarvisRevision.current, flashes: current.flashes + 1 };
      setBreakingFlashes(payload.breaking_flashes);
    }
  }, []);

  const applySnapshot = useCallback((snap: SnapshotResponse, since?: JarvisRevision, sinceConnectors = connectorRevision.current): void => {
    setCells(new Map(snap.cells.map((cell) => [cell.cell_id, cell])));
    setPicks(snap.picks);
    setHoldings(snap.holdings.filter((holding) => holding.active));
    setMarketMode(snap.market_data_mode);
    setServerPhase(snap.phase);
    setDartFailClosed(snap.dart_fail_closed);
    setDartFresh(snap.dart_fresh);
    setDartFreshSec(snap.dart_fresh_sec);
    setLiveItemsIngested(snap.live_items_ingested ?? null);
    setAvgQuality(snap.quality_summary?.avg_score ?? null);
    if (sinceConnectors === connectorRevision.current) {
      ++connectorRevision.current;
      setConnectorSummary(snap.connectors_summary);
    }
    if (snap.playbooks) setPlaybooks(snap.playbooks);
    if (snap.sector_desk) setSectorDesk((previous) => previous ?? snap.sector_desk);
    applyJarvisPayload(snap, since);
  }, [applyJarvisPayload]);

  const refreshPicks = useCallback(async (date = kstDateToday()): Promise<void> => {
    const request = ++picksRequest.current;
    const result = await client.getRecommendedPicks(date);
    if (!result.ok) throw new Error("picks_failed");
    if (request === picksRequest.current) setPicks(result.picks);
  }, []);

  const refreshPlaybooks = useCallback(async (): Promise<void> => {
    const request = ++playbooksRequest.current;
    const result = await client.getHoldingPlaybooks();
    if (request === playbooksRequest.current) setPlaybooks(result);
  }, []);

  const refreshSituation = useCallback(async (): Promise<void> => {
    const request = ++situationRequest.current;
    const result = await client.getHourlySituation();
    if (!result.ok) throw new Error("hourly_situation_failed");
    if (request === situationRequest.current) setSituation(result);
  }, []);

  const [dataRevision, setDataRevision] = useState(0);

  useEffect(() => {
    if (demo) {
      setSectorDesk(demoSectorDesk(selectedSectorId));
      setSectorStatus(undefined);
      return;
    }
    let current = true;
    setSectorStatus(undefined);
    void client.getSectorDesk(selectedSectorId).then((desk) => {
      if (current) setSectorDesk(desk);
    }).catch(() => {
      if (current) setSectorStatus("섹터 데이터 조회 불가");
    });
    return () => { current = false; };
  }, [dataRevision, demo, selectedSectorId]);

  useEffect(() => {
    if (tab !== "cockpit" || focusSectorChip.current !== selectedSectorId || !selectedSectorId) return;
    document.querySelector<HTMLButtonElement>(`[data-sector-chip="${selectedSectorId}"]`)?.focus({ preventScroll: true });
    focusSectorChip.current = undefined;
  }, [tab, selectedSectorId]);

  useEffect(() => {
    let disposed = false;
    const since = jarvisRevision.current;
    const sinceConnectors = connectorRevision.current;
    client.getInitialSnapshot().then((snap) => {
      if (!snap.ok) throw new Error("snapshot_failed");
      if (disposed || snapshotRecovered.current) return;
      applySnapshot(snap, since, sinceConnectors);
      connectedRef.current = true;
      demoRef.current = false;
      setOffline(false);
      setDemo(false);
    }).catch(() => {
      if (disposed || connectedRef.current || snapshotRecovered.current) return;
      const fallback = scenarioRef.current as ShadowScenario;
      applySnapshot(demoSnapshot(fallback, new Map()));
      setSituation(demoHourlySituation(fallback));
      setPlaybooks(demoHoldingPlaybooks());
      setOffline(true);
      demoRef.current = true;
      setDemo(true);
    });
    return () => { disposed = true; };
  }, [applySnapshot]);

  useEffect(() => {
    void refreshPlaybooks().catch(() => undefined);
  }, [refreshPlaybooks]);

  useEffect(() => client.subscribeTick(
    (tick) => {
      const wasDisconnected = !connectedRef.current;
      const wasDemo = demoRef.current;
      connectedRef.current = true;
      demoRef.current = false;
      setOffline(false);
      setDemo(false);
      if (wasDemo) {
        setPicks([]);
        setHoldings([]);
        ++playbooksRequest.current;
        setPlaybooks([]);
        setSituation(null);
        setScorecard(null);
        setHealth(null);
        setAvgQuality(null);
        setSectorDesk(undefined);
        const since = jarvisRevision.current;
        void client.getInitialSnapshot().then((snapshot) => {
          if (!snapshot.ok || !connectedRef.current) return;
          applyJarvisPayload(snapshot, since);
          setHoldings(snapshot.holdings.filter((holding) => holding.active));
          setCells((previous) => {
            const recovered = new Map(snapshot.cells.map((cell) => [cell.cell_id, cell]));
            for (const [id, cell] of previous) recovered.set(id, cell);
            return recovered;
          });
        }).catch(() => undefined);
      }
      applyJarvisPayload(tick);
      if (tick.jarvis_briefing) briefingOnStream.current = true;
      if (tick.breaking_flashes !== undefined) setFlashesOnStream(true);
      if (tick.connectors_summary || wasDemo) {
        ++connectorRevision.current;
        setConnectorSummary(tick.connectors_summary);
      }
      if (wasDemo) burstAtRef.current.clear();
      recordBursts(tick.dirty_cells);
      setTickSeq(tick.tick_seq);
      setCells((prev) => client.mergeDirtyCells(wasDemo ? new Map() : prev, tick));
      setServerPhase(normalizeMarketPhase(tick.kst_phase));
      if (tick.market_data_mode) setMarketMode(tick.market_data_mode);
      setDartFailClosed(tick.dart_fail_closed);
      if (tick.dart_fresh !== undefined) setDartFresh(tick.dart_fresh);
      if (tick.dart_age_sec !== undefined) setDartFreshSec(tick.dart_age_sec);
      if (tick.ingested_count !== undefined) setLiveItemsIngested(tick.ingested_count);
      setWatchAlert(tick.watchlist_alert?.level === "NONE" ? null : tick.watchlist_alert);
      const key = tickStateKey(tick);
      if (wasDisconnected || key !== refreshKey.current) {
        refreshKey.current = key;
        setDataRevision((n) => n + 1);
        void refreshPicks(tick.picks_ref || undefined).catch(() => undefined);
        void refreshPlaybooks().catch(() => undefined);
      }
    },
    () => {
      connectedRef.current = false;
      briefingOnStream.current = false;
      setFlashesOnStream(false);
      ++connectorRevision.current;
      setConnectorSummary(undefined);
      setOffline(true);
    },
  ), [applyJarvisPayload, recordBursts, refreshPicks, refreshPlaybooks]);

  useEffect(() => {
    if (demo || offline) return;
    let disposed = false;
    let inFlight = false;
    async function poll(): Promise<void> {
      if (inFlight) return;
      inFlight = true;
      const since = connectorRevision.current;
      try {
        const summary = await client.getConnectorSummary?.();
        if (summary && !disposed && since === connectorRevision.current) {
          ++connectorRevision.current;
          setConnectorSummary(summary);
        }
      } catch {
        // Older servers can omit the summary route.
      } finally {
        inFlight = false;
      }
    }
    const timer = setInterval(() => void poll(), CONNECTOR_POLL_MS);
    return () => {
      disposed = true;
      clearInterval(timer);
    };
  }, [demo, offline]);

  useEffect(() => {
    if (!offline || connectedRef.current) return;
    let disposed = false;
    let inFlight = false;
    let timer: ReturnType<typeof setTimeout> | null = null;
    let delay = RECOVERY_MIN_MS;

    function scheduleRecovery(): void {
      if (disposed || connectedRef.current) return;
      timer = setTimeout(() => {
        timer = null;
        void recover();
      }, delay);
      delay = Math.min(delay * 2, RECOVERY_MAX_MS);
    }

    async function recover(): Promise<void> {
      if (disposed || connectedRef.current || inFlight) return;
      inFlight = true;
      const since = jarvisRevision.current;
      try {
        const snap = await client.getInitialSnapshot();
        if (!snap.ok) throw new Error("snapshot_failed");
        if (disposed || connectedRef.current) return;
        snapshotRecovered.current = true;
        applySnapshot(snap, since);
        connectedRef.current = true;
        demoRef.current = false;
        setOffline(false);
        setDemo(false);
        setHourlyError(null);
        setTabError(null);
        setTraceError(null);
        void refreshPlaybooks().catch(() => undefined);
        void refreshSituation().catch(() => undefined);
      } catch {
        scheduleRecovery();
      } finally {
        inFlight = false;
      }
    }

    function handleOnline(): void {
      delay = RECOVERY_MIN_MS;
      if (timer !== null) clearTimeout(timer);
      timer = null;
      void recover();
    }

    scheduleRecovery();
    window.addEventListener("online", handleOnline);
    return () => {
      disposed = true;
      if (timer !== null) clearTimeout(timer);
      window.removeEventListener("online", handleOnline);
    };
  }, [applySnapshot, offline, refreshPlaybooks, refreshSituation]);

  useEffect(() => {
    if (demo || offline) return;
    const timer = setInterval(() => void refreshSituation().catch(() => undefined), SITUATION_POLL_MS);
    return () => clearInterval(timer);
  }, [demo, offline, refreshSituation]);

  useEffect(() => {
    if (client.transport !== "rest" || demo || flashesOnStream) return;
    const controller = new AbortController();
    let inFlight = false;
    async function pollBreaking(): Promise<void> {
      if (inFlight) return;
      inFlight = true;
      const since = jarvisRevision.current;
      try {
        const result = await client.getBreakingFlashes(controller.signal);
        if (!controller.signal.aborted && result.ok) {
          applyJarvisPayload({
            breaking_flashes: result.breaking_flashes,
            jarvis_briefing: briefingOnStream.current ? undefined : result.jarvis_briefing,
          }, since);
        }
      } catch {
        // Older servers may omit the route. Keep any snapshot already received.
      } finally {
        inFlight = false;
      }
    }
    void pollBreaking();
    const timer = setInterval(() => void pollBreaking(), BREAKING_POLL_MS);
    return () => {
      clearInterval(timer);
      controller.abort();
    };
  }, [applyJarvisPayload, demo, flashesOnStream]);

  const loadFallbackSituation = !jarvisBriefing && tab !== "situation";
  useEffect(() => {
    if (!demo && loadFallbackSituation) void refreshSituation().catch(() => undefined);
  }, [dataRevision, demo, loadFallbackSituation, refreshSituation]);

  useEffect(() => {
    if (tab !== "cockpit" || playbookFocusRequest === pendingPlaybookFocus.current) return;
    pendingPlaybookFocus.current = playbookFocusRequest;
    playbookHeading.current?.focus({ preventScroll: true });
  }, [playbookFocusRequest, tab]);

  useEffect(() => {
    const iv = setInterval(() => setClockTime(Date.now()), 1000);
    return () => clearInterval(iv);
  }, []);

  useEffect(() => {
    if (!demo) return;
    const iv = setInterval(() => {
      const seq = tickSeq + 1;
      const now = Date.now();
      const phase = phaseFromKstClock(kstClock(now), kstDayOfWeek(now));
      const tick = demoTick(seq, scenario as ShadowScenario, phase);
      recordBursts(tick.dirty_cells);
      setTickSeq(seq);
      setCells((prev) => client.mergeDirtyCells(prev, tick));
    }, 2000);
    return () => clearInterval(iv);
  }, [demo, recordBursts, scenario, tickSeq]);

  useEffect(() => {
    if (tab !== "scorecard" && tab !== "health" && tab !== "situation") return;
    let disposed = false;
    setTabError(null);
    if (demo) {
      if (tab === "scorecard") setScorecard(demoScorecardFallback());
      if (tab === "health") setHealth(demoConnectorsFallback());
    } else if (tab === "situation") {
      void refreshSituation().catch((error) => {
        if (!disposed) setTabError(`1H 정세 조회 실패 — ${errorMessage(error)}`);
      });
    } else {
      const load = tab === "health"
        ? client.getConnectorHealth().then((result) => { if (!disposed) setHealth(result); })
        : client.getForwardScorecard().then((result) => { if (!disposed) setScorecard(result); });
      void load.catch((error) => { if (!disposed) setTabError(`조회 실패 — ${errorMessage(error)}`); });
    }
    return () => { disposed = true; };
  }, [tab, demo, dataRevision, refreshSituation]);

  function handleCellClick(cellId: string): void {
    const sector = cellId.slice(0, 3);
    if (/^C0[1-9]$/.test(sector)) {
      setSelectedSectorId(sector);
      setTab("cockpit");
    }
    const request = ++evidenceRequest.current;
    setSelectedCell(cellId);
    setCellEvidence([]);
    setEvidenceStatus("원천 근거 조회 중…");
    void client.getCellEvidence(cellId).then((evidence) => {
      if (request !== evidenceRequest.current) return;
      setCellEvidence(evidence);
      setEvidenceStatus(null);
    }).catch((error) => {
      if (request === evidenceRequest.current) setEvidenceStatus(`원천 근거 조회 실패 — ${errorMessage(error)}`);
    });

    if (pinPending.current.has(cellId)) return;
    pinPending.current.add(cellId);
    setPinError(null);
    const weight = nextPinWeight(cells.get(cellId)?.w_pin ?? 1);
    void applyPin(cellId, weight).finally(() => pinPending.current.delete(cellId));
  }

  function closeEvidence(): void {
    ++evidenceRequest.current;
    setSelectedCell(null);
    setEvidenceStatus(null);
    setCellEvidence([]);
  }

  function onSelectSector(sector: string, focusChip = false): void {
    if (!/^C0[1-9]$/.test(sector)) return;
    if (sector !== (selectedSectorId ?? sectorDesk?.active_sector_id)) closeEvidence();
    if (focusChip) {
      focusSectorChip.current = sector;
      if (tab === "cockpit" && selectedSectorId === sector) {
        document.querySelector<HTMLButtonElement>(`[data-sector-chip="${sector}"]`)?.focus({ preventScroll: true });
        focusSectorChip.current = undefined;
      }
    }
    setSelectedSectorId(sector);
    setTab("cockpit");
  }

  async function applyPin(cellId: string, weight: number): Promise<void> {
    try {
      const result = await client.setCellPin(cellId, weight);
      if (!result.ok) throw new Error("pin_failed");
      setCells((prev) => {
        const next = new Map(prev);
        next.set(cellId, normalizeCell({ cell_id: cellId, w_pin: result.w_pin }, prev.get(cellId)));
        return next;
      });
      if (result.picks) {
        ++picksRequest.current;
        setPicks(result.picks);
      }
      const loadPicks = result.picks ? Promise.resolve() : refreshPicks();
      const loadCells = result.cells ? Promise.resolve(result.cells) : client.getInitialSnapshot().then((snap) => {
        if (!snap.ok) throw new Error("snapshot_failed");
        return snap.cells;
      });
      await Promise.all([loadPicks, loadCells.then((updates) => {
        const pending = new Set(pinPending.current);
        setCells((prev) => {
          const next = new Map(prev);
          for (const cell of updates) {
            if (cell.cell_id !== cellId && pending.has(cell.cell_id)) continue;
            const current = prev.get(cell.cell_id);
            next.set(cell.cell_id, {
              ...cell,
              w_pin: cell.cell_id === cellId ? result.w_pin : current?.w_pin ?? cell.w_pin,
            });
          }
          return next;
        });
      })]);
    } catch (error) {
      setPinError(`${cellId} 핀 반영 실패 — ${errorMessage(error)}`);
    }
  }

  async function toggleTrace(ticker: string): Promise<void> {
    const request = ++traceRequest.current;
    setTrace(null);
    setTraceError(null);
    setActiveFlashTrace(null);
    if (!activeFlashTrace && traceTicker === ticker) {
      setTraceTicker(null);
      return;
    }
    setTraceTicker(ticker);
    try {
      const result = await client.traceTicker(ticker);
      if (!result.ok) throw new Error("trace_failed");
      if (request === traceRequest.current) setTrace(result);
    } catch (error) {
      if (request === traceRequest.current) setTraceError(`TRACE FLOW 조회 실패 — ${errorMessage(error)}`);
    }
  }

  function traceFlash(flash: BreakingFlashVerdict, stock: FlashStockSelection, matchedCells: string[]): void {
    ++traceRequest.current;
    setTraceError(null);
    const key = flashTraceKey(flash, stock);
    if (key === activeFlashTrace) {
      setActiveFlashTrace(null);
      setTraceTicker(null);
      setTrace(null);
      return;
    }
    const causeCells = matchedCells.filter((id) => CELL_BY_ID.has(id));
    setActiveFlashTrace(key);
    setTraceTicker(stock.ticker);
    setTrace({
      ok: true,
      ticker: stock.ticker,
      name_ko: stock.name_ko,
      cause_cells: causeCells,
      risk_cells: [],
      flows: causeCells.map((id) => {
        const cell = cells.get(id);
        return {
          from_cell: id,
          weight: cell?.u ?? 1,
          speed_ms: Math.max(400, 1800 - (cell?.v5m ?? 0) * 220),
          polarity: flash.polarity,
        };
      }),
    });
  }

  const traceLitCells = useMemo(() => new Set(trace?.cause_cells ?? []), [trace]);
  const riskCells = useMemo(() => new Set([
    ...holdings.filter((h) => h.is_focus).flatMap((h) => h.risk_cells),
    ...pickFocusRisk,
    ...(trace?.risk_cells ?? []),
  ]), [holdings, pickFocusRisk, trace]);

  const burstCells = useMemo(() => new Set(
    [...burstAtRef.current].filter(([, at]) => clockTime - at < BURST_MS).map(([id]) => id),
  ), [cells, clockTime]);

  const arcs = useMemo(() => {
    const sorted = [...cells.values()].filter((cell) => cell.active)
      .sort((a, b) => Number(burstCells.has(b.cell_id)) - Number(burstCells.has(a.cell_id)) ||
        b.attention_score - a.attention_score || b.u - a.u || a.cell_id.localeCompare(b.cell_id));
    const byWindow = WINDOWS.map(({ windowId }) => sorted.filter(({ cell_id }) => cell_id.startsWith(`${windowId}-`)));
    const result: (FlowArc & { burst?: number; burstAtMs?: number })[] = [];
    for (let round = 0; round < 10 && result.length < MAX_IDLE_ARCS; round++) {
      for (const windowCells of byWindow) {
        const cell = windowCells[round];
        if (!cell) continue;
        const burst = burstCells.has(cell.cell_id);
        result.push({
          fromCellId: cell.cell_id,
          weight: cell.u,
          speedMs: Math.max(400, 1800 - cell.v5m * 220),
          polarity: cell.polarity,
          burst: burst ? 1 : undefined,
          burstAtMs: burst ? burstAtRef.current.get(cell.cell_id) : undefined,
        });
        if (result.length === MAX_IDLE_ARCS) break;
      }
    }
    return result;
  }, [cells, burstCells]);

  async function runShadowCycle(): Promise<void> {
    setShadowRunning(true);
    const since = jarvisRevision.current;
    try {
      const result = await client.triggerShadowCycle(scenario === "normal" ? undefined : scenario);
      if (!result.ok) throw new Error("shadow_cycle_failed");
      if (result.snapshot) applySnapshot(result.snapshot, since);
      else await refreshPicks();
      setTickSeq((seq) => seq + 1);
      setOffline(false);
      if (demoRef.current) void refreshPlaybooks().catch(() => undefined);
      demoRef.current = false;
      setDemo(false);
    } catch {
      if (demo) {
        const fallback = scenario as ShadowScenario;
        const pins = new Map([...cells].map(([id, cell]) => [id, cell.w_pin]));
        setCells(new Map(demoSnapshot(fallback, pins).cells.map((cell) => [cell.cell_id, cell])));
        setPicks(demoPicksFallback(fallback));
      }
    } finally {
      setShadowRunning(false);
    }
  }

  async function runHourlyCheck(): Promise<void> {
    setHourlyChecking(true);
    setHourlyError(null);
    try {
      const result = await client.triggerHourlyCheck();
      if (!result.ok) throw new Error("hourly_check_failed");
      ++situationRequest.current;
      setSituation((prev) => ({
        ok: true,
        latest: result.situation,
        history: result.history ?? prev?.history ?? [],
      }));
      await refreshPlaybooks();
    } catch (error) {
      setHourlyError(`1H 정세 체크 실패 — ${errorMessage(error)}`);
    } finally {
      setHourlyChecking(false);
    }
  }

  async function mutateHolding(action: string, mutate: () => Promise<void>): Promise<boolean> {
    if (holdingPending.current) return false;
    holdingPending.current = true;
    setHoldingBusy(true);
    setHoldingError(null);
    try {
      await mutate();
      return true;
    } catch (error) {
      setHoldingError(`${action} 실패 — ${errorMessage(error)}`);
      return false;
    } finally {
      holdingPending.current = false;
      setHoldingBusy(false);
    }
  }

  async function refreshAfterHoldingChange(): Promise<void> {
    try {
      await refreshPlaybooks();
    } catch (error) {
      setHoldingError(`플레이북 조회 실패 — ${errorMessage(error)}`);
    }
  }

  function saveHolding(holding: HoldingInput): Promise<boolean> {
    return mutateHolding("보유·감시 기록 저장", async () => {
      const result = await client.upsertWatchlistHolding(holding);
      if (!result.ok || !result.id) throw new Error("upsert_failed");
      setHoldings((prev) => {
        const old = prev.find((row) => row.id === result.id);
        const saved: WatchlistHoldingView = {
          ...holding,
          id: result.id,
          ticker: result.ticker,
          name_ko: result.name_ko ?? holding.name_ko,
          is_focus: prev.some((row) => row.ticker === result.ticker && row.is_focus),
          active: true,
          risk_cells: result.risk_cells,
          alert_level: result.alert_level,
          alert_message_ko: old?.alert_message_ko ?? null,
        };
        return old ? prev.map((row) => row.id === saved.id ? saved : row) : [...prev, saved];
      });
      await refreshAfterHoldingChange();
    });
  }

  function removeHolding(id: string): Promise<boolean> {
    return mutateHolding("기록 삭제", async () => {
      const result = await client.removeWatchlistHolding(id);
      if (!result.ok || result.active) throw new Error("remove_failed");
      const removed = holdings.find((row) => row.id === id);
      ++playbooksRequest.current;
      setHoldings((prev) => prev.filter((row) => row.id !== id));
      setPlaybooks((prev) => prev.filter((pb) => pb.holding_id ? pb.holding_id !== id
        : !(pb.ticker === removed?.ticker && pb.kind === (removed.kind ?? "HOLDING"))));
      await refreshAfterHoldingChange();
    });
  }

  function setFocus(ticker: string): Promise<boolean> {
    return mutateHolding("포커스 변경", async () => {
      const result = await client.setFocusHolding(ticker);
      if (!result.ok) throw new Error("focus_failed");
      setPickFocusRisk(holdings.some((row) => row.ticker === result.ticker) ? [] : result.risk_cells);
      setHoldings((prev) => prev.map((row) => ({
        ...row,
        is_focus: row.ticker === result.ticker,
        risk_cells: row.ticker === result.ticker ? result.risk_cells : row.risk_cells,
      })));
    });
  }

  const traceMode = traceTicker !== null;
  const kstClock_ = kstClock(clockTime);
  const day = kstDayOfWeek(clockTime);
  const localPhase = phaseFromKstClock(kstClock_, day);
  const phase = day === 0 || day === 6 ? localPhase : serverPhase ?? localPhase;
  const dartStatus = dartFailClosed ? "FAIL-CLOSED"
    : dartFresh === false || (dartFreshSec !== null && dartFreshSec > 60) ? "지연"
      : dartFresh === true || dartFreshSec !== null ? "최신" : "신선도 미확인";
  const modeLabel = offline ? (demo ? "OFFLINE DEMO (읽기 전용)" : "연결 끊김")
    : marketMode ? MARKET_MODE_LABEL[marketMode] : "시세 모드 미확인";
  const integrity = dataIntegrity(offline, connectorSummary);
  const briefing = jarvisBriefing ?? deriveJarvisBriefing({
    generatedAt: new Date(clockTime).toISOString(),
    phase,
    marketMode,
    offline,
    dartReady: dartFailClosed === false && dartStatus === "최신",
    picks,
    hourly: situation?.latest ?? null,
    holdings,
    playbooks,
    flashCount: breakingFlashes?.length ?? 0,
  });
  const candidates = [...(sectorDesk?.prime_value_volume_picks ?? []), ...(sectorDesk?.active_sector_stocks ?? [])];
  const actionable = (candidate: (typeof candidates)[number]): boolean => {
    const plan = candidate.downside_shield;
    return (candidate.highlight_tier === "PRIME_VALUE_VOLUME" || candidate.highlight_tier === "SECTOR_LEADER") &&
      !!plan && !plan.entry_blocked && !plan.is_chase_capped &&
      plan.stop_loss_price_krw > 0 && plan.stop_loss_price_krw < plan.safe_entry_price_krw &&
      plan.target_price_krw > plan.safe_entry_price_krw &&
      plan.max_loss_pct > 0 && plan.max_loss_pct <= 3 && plan.risk_reward_ratio >= 1.8;
  };
  const entryPause = offline ? "데이터 수신 끊김 · 재연결 대기"
    : phase !== "ACTIVE" ? `${PHASE_LABEL_KO[phase]} · 신규 진입 대기`
    : dartStatus !== "최신" || sectorDesk?.dart_fresh === false ? "DART 공시 신선도 확인 대기 · 신규 진입 차단"
    : briefing.regime === "RISK_OFF" ? "위험회피 국면 · 신규 진입 차단"
    : !sectorDesk ? "섹터 데이터 수신 대기"
    : sectorDesk.entry_allowed ? undefined : sectorDesk.entry_block_reason_ko || "신규 진입 차단";
  const eligible = entryPause === undefined
    ? candidates.filter((candidate) => !briefing.urgent_sell_tickers.includes(candidate.ticker) && actionable(candidate))
    : [];
  const buy = eligible.find(({ ticker }) => ticker === briefing.top_buy_ticker) ?? eligible[0];
  const decisionModel: JarvisDecisionModel = {
    operation: offline ? "수신 재연결 중" : phase === "ACTIVE" ? "실시간 감시" :
      phase === "PRE_OPEN" ? "개장 전 준비" : phase === "LOCKED" ? "장 마감 점검" : "장 마감 · 익일 준비",
    buy: buy?.downside_shield ? {
      ticker: buy.ticker, name: buy.name_ko,
      entry: buy.downside_shield.safe_entry_price_krw, target: buy.downside_shield.target_price_krw,
    } : undefined,
    buyReason: buy ? undefined : entryPause ?? "적격 매수 후보 없음 · 관망",
    blocked: candidates.find(({ highlight_tier }) => highlight_tier === "MINE_BLOCKED")?.name_ko,
    avoid: candidates.find(({ highlight_tier }) => highlight_tier === "WAIT_PULLBACK")?.name_ko,
    sell: sectorDesk?.sell_desk_alerts[0]?.name_ko ??
      holdings.find(({ ticker }) => briefing.urgent_sell_tickers.includes(ticker))?.name_ko ??
      briefing.urgent_sell_tickers[0],
  };

  return (
    <div className="radial-root" data-testid="radial-root">
      {/* 상단 상태바 */}
      <header className="top-bar" data-testid="top-bar">
        <h1 className="top-purpose">글로벌·공시 → 매수·방어 상황실</h1>
        <span className="tb-item" data-testid="kst-clock">{kstClock_} KST</span>
        <span className="tb-item" data-testid="phase-badge">{PHASE_LABEL_KO[phase]}</span>
        <span className="tb-item" data-testid="dart-status" title="Open DART 60초 Fail-Closed 신선도">
          <span className={`dart-dot${dartStatus === "최신" ? "" : " stale"}`} />
          DART {dartStatus}{dartFreshSec !== null ? ` · ${dartFreshSec}초` : ""}
        </span>
        <button type="button" className={`tb-badge integrity-badge ${integrity.tone}`}
          data-testid="data-integrity-badge" data-tone={integrity.tone}
          title={integrity.title} onClick={() => setTab("health")}>{integrity.text}</button>
        <span className={`tb-badge${offline ? " offline" : marketMode === "LIVE_TOSS" ? " live" : ""}`} data-testid="market-mode">
          {modeLabel}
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
        <span className={`autopilot-pill${offline ? " reconnecting" : ""}`}>
          {offline ? "자동 재연결 중…" : "AUTOPILOT · 자동복구"}
        </span>
        <span className="sim-capsule">
          <button
            type="button"
            className={`tb-btn${hourlyChecking ? " running" : ""}`}
            onClick={() => void runHourlyCheck()}
            disabled={hourlyChecking}
            data-testid="hourly-check"
          >
            {hourlyChecking ? "체크 중…" : "[1H 정세 체크]"}
          </button>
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
      <FlowCanvas arcs={arcs} trace={trace} />

      {/* 외곽 10개 창 */}
      {WINDOWS.map((w) => {
        const telemetry: WindowTelemetry = {
          windowHealth: offline ? undefined : connectorSummary?.by_window?.[w.windowId],
          quoteMode: offline ? undefined : marketMode,
          burstCells,
        };
        return (
          <RadialWindow
            key={w.windowId}
            windowId={w.windowId}
            titleKo={w.titleKo}
            gridArea={w.gridArea}
            cells={CELL_CATALOG.filter((c) => c.windowId === w.windowId)}
            cellState={cells}
            riskCells={riskCells}
            traceLitCells={traceLitCells}
            traceMode={traceMode}
            onCellClick={handleCellClick}
            onCellHover={() => undefined}
            onSelectSector={(sector) => onSelectSector(sector, true)}
            {...telemetry}
          />
        );
      })}

      {/* 중앙 허브 */}
      <section className="center-hub" data-testid="center-hub" data-hub-anchor data-trace-active={traceMode}>
        <JarvisCommandBar
          briefing={briefing}
          decisionModel={decisionModel}
          activeTicker={activeFlashTrace ? null : traceTicker}
          onTrace={(ticker) => {
            setTab("cockpit");
            void toggleTrace(ticker);
          }}
          onViewPlaybooks={() => {
            setTab("cockpit");
            setPlaybookFocusRequest((request) => request + 1);
          }}
        />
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
              {t.id === "breaking" && <span className="hub-tab-count">{breakingFlashes?.length ?? briefing.active_flash_count}</span>}
            </button>
          ))}
        </nav>
        <div className="hub-body">
          {(hourlyError || (tabError && tab !== "cockpit")) && <div className="hub-status">
            {hourlyError && <div role="alert" className="empty-hint" title={hourlyError}>{hourlyError}</div>}
            {tabError && tab !== "cockpit" && <div role="alert" className="empty-hint" title={tabError}>{tabError}</div>}
          </div>}
          {tab === "cockpit" && (
            <CockpitTab
              picks={picks}
              traceTicker={activeFlashTrace ? null : traceTicker}
              traceError={traceError}
              onToggleTrace={(ticker) => void toggleTrace(ticker)}
              holdings={holdings}
              onSaveHolding={saveHolding}
              onRemoveHolding={removeHolding}
              onSetFocus={setFocus}
              holdingBusy={holdingBusy}
              holdingError={holdingError}
              watchAlert={watchAlert}
              offline={demo}
              playbooks={playbooks}
              selectedCell={selectedCell}
              cellEvidence={cellEvidence}
              evidenceStatus={evidenceStatus}
              pinError={pinError}
              playbookHeadingRef={playbookHeading}
              onCloseEvidence={closeEvidence}
              sectorDesk={sectorDesk}
              selectedSectorId={selectedSectorId}
              onSelectSector={onSelectSector}
              sectorStatus={sectorStatus ?? (selectedSectorId && selectedSectorId !== sectorDesk?.active_sector_id
                ? "섹터 후보 조회 중…" : undefined)}
              orderOffline={offline || demo}
              apiClient={client}
              sessionOrders={sessionOrders}
              sessionLedger={sessionLedger.current}
              onSessionOrdersChange={setSessionOrders}
            />
          )}
          {tab === "situation" && <SituationTab situation={situation} />}
          {tab === "scorecard" && <ScorecardTab scorecard={scorecard} />}
          {tab === "health" && <HealthTab health={health} summary={offline ? undefined : connectorSummary} />}
          {tab === "breaking" && <BreakingTab flashes={breakingFlashes} activeTrace={activeFlashTrace} onTrace={traceFlash} />}
        </div>
      </section>
    </div>
  );
}
