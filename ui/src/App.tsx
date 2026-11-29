/**
 * 아부지 조종석 메인 앱 — 10×10 방사형 히트맵 + 중앙 허브 + 흐름선 캔버스.
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ApiClient, EMPTY_ACCOUNT, deriveJarvisBriefing, kstClock, kstDateToday, kstDayOfWeek, normalizeCell, normalizeMarketPhase, phaseFromKstClock } from "./api/client";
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
  AccountSummaryView,
  GlobalMoneyFlowView,
  SectorStockDeskItem,
  TossSessionCredentials,
  BreakingFlashVerdict,
  CellView,
  CellCounts,
  CellPresentation,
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
} from "./api/types";
import {
  CELL_BY_ID,
  CELL_CATALOG,
  PHASE_LABEL_KO,
  SHADOW_SCENARIOS,
  WINDOWS,
  nextPinWeight,
} from "./data/cells";
import { BreakingStrip, HoldingsStrip, HubDetails, BreakingTab, EvidenceDrawer, flashTraceKey, HoldingsTab, ScorecardTab, SituationTab } from "./components/HubTabs";
import { EvidenceStrip } from "./components/EvidenceStrip";
import { HealthTab } from "./components/HealthTab";
import { FlowCanvas, type FlowArc } from "./components/FlowCanvas";
import { CommandTelemetryBar } from "./components/JarvisCommandBar";
import { AccountSummaryStrip, needsKeySetup } from "./components/AccountSummaryStrip";
import { GlobalMoneyFlowStrip, deriveGlobalMoneyFlow } from "./components/GlobalMoneyFlowStrip";
import { SignalConvergenceCore, isVerifiedSignal } from "./components/SignalConvergenceCore";
import type { KospiPrimePick } from "./components/KospiPrimePicks";
import { TossConnectModal } from "./components/TossConnectModal";
import { DecisionDesk, type DirectOrderTarget } from "./components/SectorOrderDeck";
import { krxTickKrw } from "./components/ManualOrderWindow";
import { RadialWindow } from "./components/RadialWindow";
import type { MarketPhase, ShadowScenario } from "./data/cells";

const client = new ApiClient();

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

const SNAPSHOT_TICK_FIELDS = ["regular_session_open", "market_data_mode", "kst_phase", "dart_fail_closed", "dart_fresh",
  "dart_age_sec", "global_money_flow", "ingested_count"] as const;
type SnapshotTickField = typeof SNAPSHOT_TICK_FIELDS[number];

const SESSION_REASONS: Record<string, string> = {
  PRE_OPEN: "장 개시 전(07:45 이전 PRE_OPEN) — 장전 수급·공시 확인 대기",
  LOCKED: "15:10 이후 신규 진입 잠금(LOCKED) — 당일 마감 점검 구간",
  EOD_FLAT: "15:20 당일 완결(EOD_FLAT) — 오버나잇 금지·현금화 우선",
  SCORED: "15:35 이후 장 마감 채점(SCORED) — 익일 장전 대기",
};

function dataIntegrity(offline: boolean, hydrated: boolean, counts: CellCounts, summary?: ConnectorsSummary) {
  const connectorErrors = summary?.error_count ?? summary?.degraded ?? 0;
  const title = connectorErrors ? `셀 오류 ${counts.error}칸 · 커넥터 오류 ${connectorErrors}건` : undefined;
  if (offline) return { tone: "error", text: "수신 끊김", title };
  if (!hydrated) return { tone: "neutral", text: "수신 상태 확인 중", title };
  if (counts.error > 0) return { tone: "error", text: `오류 ${counts.error}칸 · 정상 ${counts.normal}`, title };
  if (connectorErrors > 0) return { tone: "error", text: `커넥터 오류 ${connectorErrors}건`, title };
  if (counts.normal === CELL_CATALOG.length) return { tone: "verified", text: `정상 ${counts.normal}칸`, title };
  return { tone: "neutral", text: `정상 ${counts.normal} · 대기 ${counts.unavailable}`, title };
}

type CellFailure = Extract<CellPresentation, { kind: "error" | "unavailable" }>;

const SOURCE_PENDING: CellFailure = {
  kind: "unavailable", label: "출처 대기", detailKo: "공식 실시간 출처를 확인하지 못했습니다.",
};
const VERIFICATION_PENDING: CellFailure = {
  kind: "unavailable", label: "검증 대기", detailKo: "검증된 실시간 기록이 아직 없습니다.",
};
const KEY_PENDING: CellFailure = {
  kind: "unavailable", label: "키 대기", detailKo: "이 수집 경로는 키를 설정한 뒤 연결됩니다.",
};
const IP_ERROR: CellFailure = {
  kind: "error", keyword: "IP", detailKo: "토스 OpenAPI 허용 IP에 현재 호출 IP가 등록되어 있지 않습니다.",
};
const CONNECTION_ERROR: CellFailure = {
  kind: "error", keyword: "끊김", detailKo: "수집 경로가 끊겼습니다.",
};
const FETCH_ERROR: CellFailure = {
  kind: "error", keyword: "수집", detailKo: "수집 요청이 실패했습니다. 상세 상태를 확인하세요.",
};

const CELL_FAILURES = new Map<string, CellFailure>([
  ["IP_NOT_ALLOWED", IP_ERROR], ["TOSS_IP_NOT_ALLOWED", IP_ERROR],
  ["KEY_MISSING", { kind: "error", keyword: "키", detailKo: "운영 중인 수집 경로에 필요한 키가 없습니다." }],
  ["AUTH_REQUIRED", { kind: "error", keyword: "키", detailKo: "수집 경로의 API 인증 설정을 확인하세요." }],
  ["CIRCUIT_OPEN", CONNECTION_ERROR], ["OFFLINE", CONNECTION_ERROR],
  ["STALE", { kind: "error", keyword: "지연", detailKo: "수집 데이터의 신선도 기준을 초과했습니다." }],
  ["FETCH_FAILED", FETCH_ERROR],
  ["WAITING_KEY", KEY_PENDING], ["NOT_CONFIGURED", KEY_PENDING],
  ["SYNTHETIC_ONLY", SOURCE_PENDING], ["UNOFFICIAL_ONLY", SOURCE_PENDING],
  ["NO_VERIFIED_RECORDS", VERIFICATION_PENDING], ["NO_LIVE_DATA", VERIFICATION_PENDING],
]);

export function deriveCellPresentation(view?: CellView, offline = false, shadow = false): CellPresentation {
  if (offline) return { kind: "unavailable", label: "연결 대기", detailKo: "서버에 다시 연결할 때까지 기다리는 중입니다." };
  if (view?.collection_status === "VERIFIED_LIVE") {
    const sources = view.verified_sources;
    if ((shadow && !sources?.includes("public_krx")) || (sources?.length && sources.every((id) => id === "c10_shadow_feed"))) return SOURCE_PENDING;
    return view.u > 0
      ? { kind: "live-active", view, meterPct: Math.min(100, Math.max(0, Math.round(view.attention_score * 100))) }
      : { kind: "live-quiet", view };
  }
  const code = view?.error_reason_code?.trim().toUpperCase() ?? "";
  const reason = CELL_FAILURES.get(code);
  if (view?.collection_status === "ERROR" || reason?.kind === "unavailable") {
    const failure = reason ?? FETCH_ERROR;
    const detailKo = [view?.error_detail_ko, view?.error_reason_ko, view?.collection_error].find(
      (detail) => detail && /[가-힣]/.test(detail) && /^[가-힣A-Z\s.,!?·()%-]{1,240}$/.test(detail),
    );
    return detailKo ? { ...failure, detailKo } : failure;
  }
  return shadow ? SOURCE_PENDING : { kind: "unavailable", label: "확인 중", detailKo: "서버의 셀 검증 상태를 확인하고 있습니다." };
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
  const [snapshotHydrated, setSnapshotHydrated] = useState(false);
  const [globalMoneyFlow, setGlobalMoneyFlow] = useState<GlobalMoneyFlowView>();
  const [primeShortlist, setPrimeShortlist] = useState<SectorStockDeskItem[]>();
  const [serverRegularSession, setServerRegularSession] = useState<boolean>();
  const [account, setAccount] = useState<AccountSummaryView>(EMPTY_ACCOUNT);
  const [accountRevision, setAccountRevision] = useState(0);
  const [savingKeys, setSavingKeys] = useState(false);
  const [connectOpen, setConnectOpen] = useState(false);
  const [sellReview, setSellReview] = useState<{ ticker: string; request: number } | null>(null);
  const [chosenTicker, setChosenTicker] = useState<string>();
  const [clicked, setClicked] = useState<DirectOrderTarget>();
  const stockChoiceIsExplicit = useRef(false);
  const [sessionOrders, setSessionOrders] = useState<SessionOrder[]>([]);
  const sessionLedger = useRef({ pending: false, uncertain: new Set<string>() });
  const [selectedCell, setSelectedCell] = useState<string | null>(null);
  const [cellEvidence, setCellEvidence] = useState<EvidenceHeadline[]>([]);
  const [evidenceStatus, setEvidenceStatus] = useState<string | null>(null);
  const [pinError, setPinError] = useState<string | null>(null);
  const [holdingError, setHoldingError] = useState<string | null>(null);
  const [hourlyError, setHourlyError] = useState<string | null>(null);
  const [scoreError, setScoreError] = useState(false);
  const [healthError, setHealthError] = useState(false);
  const [hourlyChecking, setHourlyChecking] = useState(false);
  const [liveItemsIngested, setLiveItemsIngested] = useState<number | null>(null);
  const [avgQuality, setAvgQuality] = useState<number | null>(null);
  const [offline, setOffline] = useState(false);
  const [demo, setDemo] = useState(false);
  const [marketMode, setMarketMode] = useState<MarketDataMode>();
  const [serverPhase, setServerPhase] = useState<MarketPhase>();

  const [detail, setDetail] = useState<"situation" | "scorecard" | "health" | "breaking" | "holdings">();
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
  const evidenceAnchor = useRef<HTMLElement>();
  const accountRequest = useRef(0);
  const connectPending = useRef(false);
  const accountRead = useRef<{ generation: number; promise: Promise<AccountSummaryView> }>();
  const traceRequest = useRef(0);
  const picksRequest = useRef(0);
  const playbooksRequest = useRef(0);
  const situationRequest = useRef(0);
  const pinPending = useRef(new Set<string>());
  const holdingPending = useRef(false);
  const playbookHeading = useRef<HTMLHeadingElement>(null);
  const briefingOnStream = useRef(false);
  const jarvisRevision = useRef<JarvisRevision>({ briefing: 0, flashes: 0 });
  const connectorRevision = useRef(0);
  const streamRevision = useRef(0);
  const fieldRevisions = useRef(new Map<SnapshotTickField, number>());
  const cellRevisions = useRef(new Map<string, number>());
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

  const applySnapshot = useCallback((snap: SnapshotResponse, since?: JarvisRevision, sinceConnectors = connectorRevision.current,
    sinceStream = streamRevision.current): void => {
    setCells((current) => {
      const updated = new Map(snap.cells.map((cell) => [cell.cell_id, cell]));
      for (const [id, cell] of current) {
        if ((cellRevisions.current.get(id) ?? 0) > sinceStream) updated.set(id, cell);
      }
      return updated;
    });
    setSnapshotHydrated(true);
    const accepts = (field: SnapshotTickField) => (fieldRevisions.current.get(field) ?? 0) <= sinceStream;
    if (accepts("global_money_flow")) setGlobalMoneyFlow(snap.global_money_flow);
    setPrimeShortlist(snap.kospi_prime_picks);
    if (accepts("regular_session_open")) setServerRegularSession(snap.regular_session_open);
    if (snap.hourly_situation) setSituation(snap.hourly_situation);
    setPicks(snap.picks);
    setHoldings(snap.holdings.filter((holding) => holding.active));
    if (accepts("market_data_mode")) setMarketMode(snap.market_data_mode);
    if (accepts("kst_phase")) setServerPhase(snap.phase);
    if (accepts("dart_fail_closed")) setDartFailClosed(snap.dart_fail_closed);
    if (accepts("dart_fresh")) setDartFresh(snap.dart_fresh);
    if (accepts("dart_age_sec")) setDartFreshSec(snap.dart_fresh_sec);
    if (accepts("ingested_count")) setLiveItemsIngested(snap.live_items_ingested ?? null);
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
      return;
    }
    let current = true;
    void client.getSectorDesk(selectedSectorId).then((desk) => {
      if (current) setSectorDesk(desk);
    }).catch(() => undefined);
    return () => { current = false; };
  }, [dataRevision, demo, selectedSectorId]);

  useEffect(() => {
    let disposed = false;
    const since = jarvisRevision.current;
    const sinceConnectors = connectorRevision.current;
    const sinceStream = streamRevision.current;
    client.getInitialSnapshot().then((snap) => {
      if (!snap.ok) throw new Error("snapshot_failed");
      if (disposed || snapshotRecovered.current) return;
      applySnapshot(snap, since, sinceConnectors, sinceStream);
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
      setSnapshotHydrated(true);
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
        setDartFailClosed(null);
        setDartFresh(undefined);
        setDartFreshSec(null);
        setGlobalMoneyFlow(undefined);
        setPrimeShortlist(undefined);
        setServerRegularSession(undefined);
        const since = jarvisRevision.current;
        void client.getInitialSnapshot().then((snapshot) => {
          if (!snapshot.ok || !connectedRef.current) return;
          applyJarvisPayload(snapshot, since);
          setGlobalMoneyFlow(snapshot.global_money_flow);
          setPrimeShortlist(snapshot.kospi_prime_picks);
          setServerRegularSession(snapshot.regular_session_open);
          setHoldings(snapshot.holdings.filter((holding) => holding.active));
          setCells((previous) => {
            const recovered = new Map(snapshot.cells.map((cell) => [cell.cell_id, cell]));
            for (const [id, cell] of previous) recovered.set(id, cell);
            return recovered;
          });
        }).catch(() => undefined);
      }
      applyJarvisPayload(tick);
      if (tick.global_money_flow) setGlobalMoneyFlow(tick.global_money_flow);
      if (tick.regular_session_open !== undefined) setServerRegularSession(tick.regular_session_open);
      if (tick.jarvis_briefing) briefingOnStream.current = true;
      if (tick.breaking_flashes !== undefined) setFlashesOnStream(true);
      if (tick.connectors_summary || wasDemo) {
        ++connectorRevision.current;
        setConnectorSummary(tick.connectors_summary);
      }
      const revision = ++streamRevision.current;
      for (const field of SNAPSHOT_TICK_FIELDS) {
        if (tick[field] !== undefined) fieldRevisions.current.set(field, revision);
      }
      for (const dirty of tick.dirty_cells) {
        const id = typeof dirty === "string" ? dirty : dirty.cell_id;
        if (typeof id === "string" && CELL_BY_ID.has(id)) cellRevisions.current.set(id, revision);
      }
      if (wasDemo) burstAtRef.current.clear();
      recordBursts(tick.dirty_cells);
      setTickSeq(tick.tick_seq);
      setCells((prev) => client.mergeDirtyCells(wasDemo ? new Map() : prev, tick));
      setServerPhase(normalizeMarketPhase(tick.kst_phase));
      if (tick.market_data_mode) setMarketMode(tick.market_data_mode);
      if (tick.dart_fail_closed !== undefined) setDartFailClosed(tick.dart_fail_closed);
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
        setScoreError(false);
        setHealthError(false);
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

  useEffect(() => {
    if (!demo && !offline) void refreshSituation().catch(() => undefined);
  }, [dataRevision, demo, offline, refreshSituation]);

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
    let current = true;
    setScoreError(false);
    setHealthError(false);
    if (offline || demo) {
      setScorecard(demo ? demoScorecardFallback() : null);
      setHealth(demo ? demoConnectorsFallback() : null);
    } else {
      void client.getForwardScorecard().then((result) => { if (current) setScorecard(result); })
        .catch(() => { if (current) setScoreError(true); });
      void client.getConnectorHealth().then((result) => { if (current) setHealth(result); })
        .catch(() => { if (current) setHealthError(true); });
    }
    return () => { current = false; };
  }, [demo, offline, dataRevision]);

  function openEvidence(cellId: string): void {
    if (!CELL_BY_ID.has(cellId)) return;
    const active = document.activeElement;
    if (active instanceof HTMLElement && active !== document.body) evidenceAnchor.current = active;
    evidenceAnchor.current ??= document.querySelector<HTMLElement>(".center-hub") ?? undefined;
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

  }

  function handleCellClick(cellId: string): void {
    openEvidence(cellId);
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
    if (evidenceAnchor.current?.isConnected) evidenceAnchor.current.focus({ preventScroll: true });
    evidenceAnchor.current = undefined;
  }

  function onSelectSector(sector: string): void {
    setSelectedSectorId(sector);
    const verified = [...signalCells.values()].filter((cell) => cell.cell_id.startsWith(`${sector}-`) && isVerifiedSignal(cell));
    const strongest = verified.sort((a, b) => b.attention_score - a.attention_score)[0];
    openEvidence(strongest?.cell_id ?? `${sector}-01`);
  }

  const refreshAccount = useCallback((force = false): Promise<AccountSummaryView> => {
    if (accountRead.current?.generation === accountRequest.current) return accountRead.current.promise;
    const generation = ++accountRequest.current;
    setAccount((old) => ({ ...old, status: "checking" }));
    const promise = client.getAccountSummary(force).then((result) => {
      if (generation === accountRequest.current) setAccount((old) => ({ ...result,
        keysConfigured: result.keysConfigured ?? (needsKeySetup(result) ? false : old.keysConfigured) }));
      return result;
    }).catch((): AccountSummaryView => {
      const failed: AccountSummaryView = { ...EMPTY_ACCOUNT, status: "error", unavailableReason: "토스 계좌 조회 실패" };
      if (generation === accountRequest.current) setAccount((old) => ({
        ...(old.asOf ? old : failed), keysConfigured: old.keysConfigured, status: "error", unavailableReason: failed.unavailableReason,
      }));
      return failed;
    }).finally(() => {
      if (generation === accountRequest.current) {
        accountRead.current = undefined;
        setAccountRevision((n) => n + 1);
      }
    });
    accountRead.current = { generation, promise };
    return promise;
  }, []);

  useEffect(() => {
    if (offline || demo) {
      ++accountRequest.current;
      setAccount((old) => ({ ...EMPTY_ACCOUNT, keysConfigured: old.keysConfigured, status: "offline" }));
      return;
    }
    if (!connectPending.current) void refreshAccount();
    return () => { ++accountRequest.current; };
  }, [offline, demo, refreshAccount]);

  function recheckAccount(): Promise<AccountSummaryView> {
    return offline || demo || connectPending.current || sessionLedger.current.pending ? Promise.resolve(account) : refreshAccount(true);
  }

  async function connectAccount(credentials: TossSessionCredentials): Promise<AccountSummaryView> {
    if (connectPending.current || sessionLedger.current.pending || accountRead.current?.generation === accountRequest.current)
      throw new Error("credential_connect_failed");
    connectPending.current = true;
    setSavingKeys(true);
    const generation = ++accountRequest.current;
    setAccount((old) => ({ ...EMPTY_ACCOUNT, keysConfigured: old.keysConfigured, status: "checking" }));
    try {
      const result = await client.saveTossCredentials(credentials);
      if (generation !== accountRequest.current) return result ?? { ...EMPTY_ACCOUNT, status: "offline" };
      setSessionOrders([]);
      if (!result) return await refreshAccount(true);
      setAccount(result);
      setAccountRevision((n) => n + 1);
      return result;
    } catch (error) {
      if (generation === accountRequest.current) await refreshAccount(true);
      throw error;
    } finally {
      connectPending.current = false;
      setSavingKeys(false);
    }
  }

  async function applyPin(cellId: string, weight: number): Promise<void> {
    const sinceStream = streamRevision.current;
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
            if ((cell.cell_id !== cellId && pending.has(cell.cell_id)) ||
              (cellRevisions.current.get(cell.cell_id) ?? 0) > sinceStream) continue;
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

  const signalCells = useMemo(() => {
    if (offline || demo) return new Map<string, CellView>();
    if (marketMode !== "SHADOW") return cells;
    return new Map([...cells].filter(([id]) => !id.startsWith("C10-") || cells.get(id)?.verified_sources?.includes("public_krx")));
  }, [cells, offline, demo, marketMode]);

  const { cellPresentation, cellCounts, windowCounts } = useMemo(() => {
    const cellPresentation = new Map<string, CellPresentation>();
    const cellCounts: CellCounts = { normal: 0, error: 0, unavailable: 0 };
    const windowCounts = new Map(WINDOWS.map(({ windowId }) =>
      [windowId, { normal: 0, error: 0, unavailable: 0 }]));
    for (const { cellId, windowId } of CELL_CATALOG) {
      const presentation = deriveCellPresentation(cells.get(cellId), offline || demo,
        windowId === "C10" && marketMode === "SHADOW");
      cellPresentation.set(cellId, presentation);
      const key = presentation.kind === "live-active" || presentation.kind === "live-quiet" ? "normal" : presentation.kind;
      cellCounts[key]++;
      const counts = windowCounts.get(windowId);
      if (counts) counts[key]++;
    }
    return { cellPresentation, cellCounts, windowCounts };
  }, [cells, offline, demo, marketMode]);

  const { arcs, eligibleCellIds } = useMemo(() => {
    const arcs: FlowArc[] = [];
    const eligibleCellIds = new Set<string>();
    for (const [cellId, presentation] of cellPresentation) {
      if (presentation.kind !== "live-active" || !presentation.view.active) continue;
      const { polarity, u, v5m, attention_score } = presentation.view;
      eligibleCellIds.add(cellId);
      arcs.push({ fromCellId: cellId, polarity, weight: u, speed: 120 + 20 * Math.min(5, Math.max(0, v5m)),
        attention: attention_score, burst: burstCells.has(cellId) });
    }
    return { arcs, eligibleCellIds };
  }, [cellPresentation, burstCells]);

  async function runShadowCycle(): Promise<void> {
    setShadowRunning(true);
    const since = jarvisRevision.current;
    const sinceStream = streamRevision.current;
    const sinceConnectors = connectorRevision.current;
    try {
      const result = await client.triggerShadowCycle(scenario === "normal" ? undefined : scenario);
      if (!result.ok) throw new Error("shadow_cycle_failed");
      if (result.snapshot) applySnapshot(result.snapshot, since, sinceConnectors, sinceStream);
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
  const integrity = dataIntegrity(offline, snapshotHydrated, cellCounts, connectorSummary);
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
  const currentDate = kstDateToday(() => clockTime);
  const fallbackFlow = deriveGlobalMoneyFlow(currentDate, offline || demo ? undefined : sectorDesk,
    offline || demo ? null : situation?.latest ?? null,
    offline || demo ? undefined : jarvisBriefing ?? (situation?.latest ? briefing : undefined));
  const globalFlow = !offline && globalMoneyFlow &&
    (globalMoneyFlow.basis !== "net-flow" || globalMoneyFlow.sessionDateKst.replaceAll("-", "") === currentDate)
    ? globalMoneyFlow : fallbackFlow;
  const dartReady = dartFailClosed === false && dartStatus === "최신" && sectorDesk?.dart_fresh !== false;
  const regularClock = day >= 1 && day <= 5 && kstClock_ >= "09:00" && kstClock_ < "15:30";
  const visibleAccount = offline || demo ? { ...EMPTY_ACCOUNT, keysConfigured: account.keysConfigured, status: "offline" as const } : account;
  const regularSessionOpen = !regularClock || visibleAccount.regularSessionOpen === false || serverRegularSession === false
    ? false : visibleAccount.regularSessionOpen ?? serverRegularSession;

  const phaseLock = !!sectorDesk?.entry_block_reason_ko &&
    sectorDesk.entry_block_reason_ko === SESSION_REASONS[sectorDesk.kst_phase.toUpperCase()];
  const entryPause = offline || demo ? "데이터 수신 끊김 · 재연결 대기"
    : !snapshotHydrated || !sectorDesk ? "시장 데이터 확인 중"
    : !dartReady ? "DART 공시 신선도 확인 대기 · 신규 진입 차단"
    : [briefing.regime, sectorDesk?.regime, situation?.latest?.regime, globalFlow.regime].includes("RISK_OFF")
      ? "RISK_OFF · 위험회피 국면 · 신규 진입 차단"
    : sectorDesk?.entry_allowed === false && !phaseLock ? sectorDesk.entry_block_reason_ko || "신규 진입 차단"
    : phase === "ACTIVE" && !phaseLock && regularSessionOpen !== false && (regularSessionOpen !== true || !sectorDesk?.entry_allowed)
      ? "거래 세션 확인 중" : undefined;
  const pickMode = entryPause ? "blocked" : !regularSessionOpen || phase !== "ACTIVE" || phaseLock ? "reference" : "actionable";

  const deskStocks = [...(sectorDesk?.prime_value_volume_picks ?? []), ...(sectorDesk?.active_sector_stocks ?? [])];
  const verifiedTopPicks = globalMoneyFlow?.verifiedTopPicks;
  const sectorByTicker = new Map(deskStocks.map((stock) => [stock.ticker, stock]));
  const flowShortlist = verifiedTopPicks?.flatMap(({ ticker, traceCells }) => {
    const stock = sectorByTicker.get(ticker);
    if (!stock) return [];
    return [{
      ...stock, market: stock.market ?? "KOSPI", is_kospi200: stock.is_kospi200 ?? true,
      lit_bullish_cells: traceCells,
    }];
  });
  const shortlist = sectorDesk?.kospi_prime_picks ?? primeShortlist ?? flowShortlist;
  const candidates = shortlist ?? deskStocks;
  const recommendations = new Map(picks.map((row) => [row.ticker, row]));
  const blockedTickers = new Set([
    ...briefing.urgent_sell_tickers,
    ...(sectorDesk?.sell_desk_alerts ?? []).filter((row) => ["HIGH", "CRITICAL"].includes(row.urgency)).map((row) => row.ticker),
  ]);
  const ranked = candidates.flatMap((stock): KospiPrimePick[] => {
    const plan = stock.downside_shield;
    const recommendation = recommendations.get(stock.ticker);
    // Stored recommendations have already passed the backend KOSPI common-stock eligibility gate.
    const eligibleMarket = stock.market === "KOSPI" || (!stock.market && recommendation !== undefined);
    const mine = [...stock.alerting_risk_cells, ...(recommendation?.risk_cells ?? []), ...(recommendation?.cause_cells ?? [])]
      .some((id) => CELL_BY_ID.get(id)?.isMineShield && signalCells.get(id)?.active);
    if (entryPause || !eligibleMarket || stock.is_kospi200 === false || mine ||
      recommendation?.mine_cells_clear === false || recommendation?.dart_fresh === false || recommendation?.jev_verdict === "RISK_OFF" ||
      (!shortlist && !recommendation && stock.is_kospi200 !== true) || stock.kind !== "EQUITY" || stock.is_common_stock === false ||
      marketMode === "SHADOW" || stock.is_preferred || stock.is_etf || blockedTickers.has(stock.ticker) || stock.mine_block_reason_ko ||
      !["PRIME_VALUE_VOLUME", "SECTOR_LEADER"].includes(stock.highlight_tier) ||
      (pickMode === "actionable" ? stock.quote_is_live === false || (stock.quote_is_live !== true && marketMode !== "LIVE_TOSS")
        : stock.quote_is_live !== true && !["LIVE_TOSS", "PUBLIC_KRX", "PUBLIC_DELAYED"].includes(marketMode ?? "")) ||
      stock.last_price <= 0 || !plan || plan.entry_blocked || plan.is_chase_capped ||
      ![plan.safe_entry_price_krw, plan.stop_loss_price_krw, plan.target_price_krw]
        .every((price) => price > 0 && price % krxTickKrw(price, false) === 0) ||
      plan.stop_loss_price_krw >= plan.safe_entry_price_krw || plan.safe_entry_price_krw >= plan.target_price_krw ||
      (plan.safe_entry_price_krw - plan.stop_loss_price_krw) * 100 > plan.safe_entry_price_krw * 3 ||
      (plan.target_price_krw - plan.safe_entry_price_krw) * 100 < (plan.safe_entry_price_krw - plan.stop_loss_price_krw) * 180 ||
      plan.max_loss_pct <= 0 || plan.max_loss_pct > 3 || plan.risk_reward_ratio < 1.8) return [];
    const evidence = [...new Set([...stock.lit_bullish_cells, ...(recommendation?.cause_cells ?? [])])]
      .flatMap((cellId) => {
        const cell = signalCells.get(cellId);
        return cell && isVerifiedSignal(cell) && cell.polarity >= 0.15 && !CELL_BY_ID.get(cellId)?.isMineShield
          ? [{ cellId, sources: cell.verified_sources ?? [], asOf: cell.last_verified_at ?? null }] : [];
      });
    return evidence.length ? [{ stock, recommendation, evidence }] : [];
  }).sort((a, b) => Number(b.stock.highlight_tier === "PRIME_VALUE_VOLUME") - Number(a.stock.highlight_tier === "PRIME_VALUE_VOLUME")
    || b.stock.value_volume_score - a.stock.value_volume_score
    || (b.recommendation?.quality_score ?? 0) - (a.recommendation?.quality_score ?? 0) || a.stock.ticker.localeCompare(b.stock.ticker));
  const seenTickers = new Set<string>();
  const primePicks = ranked.filter(({ stock }) => {
    if (seenTickers.has(stock.ticker)) return false;
    seenTickers.add(stock.ticker);
    return true;
  }).slice(0, 2);
  const listedChoice = primePicks.some(({ stock }) => stock.ticker === chosenTicker);
  const topPrimeTicker = pickMode === "actionable" ? primePicks[0]?.stock.ticker : undefined;
  const lead = (offline || demo ? [] : breakingFlashes ?? [])
    .flatMap((flash) => flash.buy_candidates)
    .find((stock) => stock.action === "BUY_CANDIDATE" && !stock.is_mine && stock.ticker.length === 6);
  const keepChoice = listedChoice || clicked?.ticker === chosenTicker;
  const orderTicker = keepChoice ? chosenTicker : topPrimeTicker ?? (primePicks.length === 0 ? lead?.ticker : undefined);
  const direct = clicked?.ticker === orderTicker ? clicked : lead && orderTicker === lead.ticker ? orderTarget(lead) : undefined;
  useEffect(() => {
    if (listedChoice || clicked?.ticker === chosenTicker) return;
    setChosenTicker(topPrimeTicker);
  }, [listedChoice, clicked, chosenTicker, topPrimeTicker]);

  function orderTarget(stock: FlashStockSelection): DirectOrderTarget {
    const lastPrice = stock.current_price ?? 0;
    return {
    ticker: stock.ticker, name: stock.name_ko, lastPrice,
    entry: stock.entry_guide ?? lastPrice, stop: stock.stop_loss_guide ?? 0, target: stock.take_profit_guide ?? 0,
    side: stock.is_held ? "SELL" : "BUY",
    buyBlock: stock.action === "AVOID_ENTRY" || stock.is_mine ? "이 종목은 지금 사지 마십시오." : undefined,
    };
  }

  function reviewSell(ticker: string): void {
    setSellReview((previous) => ({ ticker, request: (previous?.request ?? 0) + 1 }));
    setDetail(undefined);
    requestAnimationFrame(() => document.querySelector<HTMLElement>(".manual-desk")?.focus({ preventScroll: true }));
  }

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
          data-cell-normal-count={cellCounts.normal} data-cell-error-count={cellCounts.error}
          data-cell-unavailable-count={cellCounts.unavailable}
          title={integrity.title} onClick={() => setDetail("health")}>{integrity.text}</button>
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

      <div data-flow-gutter="left" aria-hidden="true" />
      <div data-flow-gutter="right" aria-hidden="true" />
      <FlowCanvas arcs={arcs} eligibleCellIds={eligibleCellIds} trace={trace} />

      {/* 외곽 10개 창 */}
      {WINDOWS.map((w) => {
        const counts = windowCounts.get(w.windowId);
        if (!counts) return null;
        return (
          <RadialWindow
            key={w.windowId}
            windowId={w.windowId}
            titleKo={w.titleKo}
            gridArea={w.gridArea}
            cells={CELL_CATALOG.filter((c) => c.windowId === w.windowId)}
            cellState={cells}
            cellPresentation={cellPresentation}
            counts={counts}
            offline={offline || demo}
            riskCells={riskCells}
            traceLitCells={traceLitCells}
            traceMode={traceMode}
            onCellClick={handleCellClick}
            onCellHover={() => undefined}
            onSelectSector={onSelectSector}
          />
        );
      })}

      <section className="center-hub" data-testid="center-hub" data-hub-anchor data-trace-active={traceMode}>
        <div className="hub-zone--overview" data-testid="zone1-strip" data-flow-mask="text">
          <AccountSummaryStrip model={visibleAccount} onOpenConnect={() => setConnectOpen(true)} onRecheck={recheckAccount}
            busy={savingKeys || sessionLedger.current.pending} />
        </div>
        <CommandTelemetryBar summary={offline || demo ? undefined : connectorSummary} scorecard={scorecard} scoreError={scoreError}
          onScore={() => setDetail("scorecard")} onHealth={() => setDetail("health")}>
          <GlobalMoneyFlowStrip model={globalFlow} currentDateKst={currentDate} onOpenSituation={() => setDetail("situation")} />
        </CommandTelemetryBar>
        <SignalConvergenceCore cells={signalCells} cellPresentation={cellPresentation} breakingFlashes={offline || demo ? [] : breakingFlashes}
          verifiedConnectorsCount={offline || demo ? 0 : connectorSummary?.verified_live_ok ?? 0}
          cellCounts={cellCounts} activeTraceTicker={traceTicker} onSelectCell={openEvidence}
          onChooseStock={(stock) => { stockChoiceIsExplicit.current = true; setClicked(orderTarget(stock)); setChosenTicker(stock.ticker); setSellReview(null); }}
          onLeadingStock={(stock) => {
            if (stockChoiceIsExplicit.current || primePicks.length > 0) return;
            if (!stock) {
              setClicked((previous) => previous ? undefined : previous);
              setChosenTicker((previous) => previous ? undefined : previous);
              return;
            }
            setClicked((previous) => previous?.ticker === stock.ticker ? previous : orderTarget(stock));
            setChosenTicker((previous) => previous === stock.ticker ? previous : stock.ticker);
          }}
          onTraceTicker={(ticker) => void toggleTrace(ticker)} onTraceFlash={traceFlash}
          hasCandidates={primePicks.length > 0} />
        <BreakingStrip flashes={breakingFlashes} cells={signalCells} onTrace={traceFlash} onOpen={() => setDetail("breaking")} />
        <DecisionDesk picks={primePicks} chosenTicker={orderTicker} direct={direct}
          onChooseTicker={(ticker) => { stockChoiceIsExplicit.current = true; setClicked(undefined); setChosenTicker(ticker); setSellReview(null); }}
          emptyReason={entryPause ?? (pickMode === "reference" ? "장외 참고 · 검증된 후보 없음" : "검증된 KOSPI 대형주 후보 없음")}
          pickMode={pickMode} traceTicker={activeFlashTrace ? null : traceTicker} sellReview={sellReview} playbooks={playbooks}
          dartReady={dartReady} regularSessionOpen={regularSessionOpen} accountStatus={visibleAccount.status}
          keysConfigured={visibleAccount.keysConfigured} needsSetup={needsKeySetup(visibleAccount) && client.canConfigureTossSession && visibleAccount.canConfigureInApp !== false}
          ipBlocked={visibleAccount.connectionIssue === "toss_ip_not_allowed"}
          accountBusy={visibleAccount.status === "checking" || savingKeys} onRecheckToss={recheckAccount}
          accountRevision={accountRevision} actions={client} offline={offline || demo}
          orders={sessionOrders} ledger={sessionLedger.current} onOrdersChange={setSessionOrders}
          onTrace={(ticker) => void toggleTrace(ticker)} onEvidence={openEvidence} onOpenTossConnect={() => setConnectOpen(true)} />
        <HoldingsStrip holdings={holdings} playbooks={playbooks} watchAlert={watchAlert} sellAlerts={sectorDesk?.sell_desk_alerts}
          onOpen={() => setDetail("holdings")} onReviewSell={reviewSell} />
      </section>
      {(pinError || traceError || hourlyError) && <button type="button" className="cockpit-error" role="alert"
        onClick={() => { setPinError(null); setTraceError(null); setHourlyError(null); }}>{pinError || traceError || hourlyError} · 닫기</button>}
      {detail && <HubDetails title={({ situation: "1H 정세", scorecard: "전진 채점", health: "커넥터 헬스", breaking: "속보 데스크", holdings: "보유종목 관리" })[detail]}
        onClose={() => setDetail(undefined)}>
        {detail === "situation" && <SituationTab situation={situation} />}
        {detail === "scorecard" && <>{scoreError && <p role="alert">채점 조회 실패</p>}<ScorecardTab scorecard={scorecard} /></>}
        {detail === "health" && <>{healthError && <p role="alert">헬스 조회 실패</p>}<HealthTab health={health} summary={offline ? undefined : connectorSummary}
          counts={cellCounts} presentations={cellPresentation} onOpenEvidence={openEvidence} /></>}
        {detail === "breaking" && <BreakingTab flashes={breakingFlashes} activeTrace={activeFlashTrace} onTrace={traceFlash} />}
        {detail === "holdings" && <HoldingsTab picks={picks} holdings={holdings} playbooks={playbooks}
          watchAlert={watchAlert} sellAlerts={sectorDesk?.sell_desk_alerts} holdingBusy={holdingBusy} holdingError={holdingError}
          onSaveHolding={saveHolding} onRemoveHolding={removeHolding} onSetFocus={setFocus} playbookHeadingRef={playbookHeading}
          onReviewSell={reviewSell} />}
      </HubDetails>}
      {selectedCell && evidenceAnchor.current && (
        <EvidenceDrawer anchor={evidenceAnchor.current} onClose={closeEvidence}>
          <EvidenceStrip selectedCell={selectedCell} evidence={cellEvidence} status={evidenceStatus}
            presentation={cellPresentation.get(selectedCell)} onClose={closeEvidence} />
        </EvidenceDrawer>
      )}
      {connectOpen && <TossConnectModal account={visibleAccount}
        canConfigureInApp={client.canConfigureTossSession && visibleAccount.canConfigureInApp !== false}
        accountBusy={visibleAccount.status === "checking"} onCheck={recheckAccount} onConnectSession={connectAccount} onClose={() => setConnectOpen(false)} />}
    </div>
  );
}
