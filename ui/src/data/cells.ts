/**
 * 방사형 레이아웃 + 100개 셀 카탈로그.
 * 원천: docs/radial_intelligence_trading_design.md §1/§3 + config/cell_catalog.json (Phase 0 확정본).
 * 위치: 상단 C01·C02·C03, 좌측 C09·C10, 우측 C04·C05, 하단 C06·C07·C08.
 */

export type HubTabId = "cockpit" | "situation" | "scorecard" | "health" | "breaking";

export type Polarity = number; // [-1.0, +1.0]

export interface CellCatalogEntry {
  cellId: string; // "C01-01" .. "C10-10"
  windowId: string; // "C01" .. "C10"
  titleKo: string;
  isMineShield: boolean;
  polarityHint: Polarity; // 카탈로그 bull/bear 규칙의 상대 강도(데모/폴백 렌더용)
}

export interface WindowDef {
  windowId: string;
  titleKo: string;
  gridArea: string; // CSS grid-area
}

/** 중앙 허브 탭. */
export const HUB_TABS: { id: HubTabId; labelKo: string }[] = [
  { id: "cockpit", labelKo: "추천 & 감시" },
  { id: "situation", labelKo: "정세 변화 1H" },
  { id: "scorecard", labelKo: "전진 채점" },
  { id: "health", labelKo: "커넥터 헬스" },
  { id: "breaking", labelKo: "속보 대응" },
];

/** Shadow 시나리오 셀렉터 (trigger_shadow_cycle `scenario`). */
export const SHADOW_SCENARIOS = [
  "normal",
  "semiconductor_surge",
  "geopolitical_risk_off",
  "mine_dilution_alert",
  "eod_score",
  "hourly_regime_shift",
  "macro_shock",
] as const;
export type ShadowScenario = (typeof SHADOW_SCENARIOS)[number];

/** 지뢰 셀(유증·CB·BW, 관리·감사의견) — BUY 지정 즉시 차단. */
export const MINE_CELLS: ReadonlySet<string> = new Set(["C09-06", "C09-07"]);

/** 셀 클릭 시 w_pin 순환: 1.0 → 2.0(PIN 금색) → 0.0(MUTE) → 1.0. */
export const PIN_CYCLE = [1.0, 2.0, 0.0] as const;
export function nextPinWeight(current: number): number {
  const i = PIN_CYCLE.indexOf(current as (typeof PIN_CYCLE)[number]);
  return PIN_CYCLE[(i + 1) % PIN_CYCLE.length] ?? 1.0;
}

/** 외곽 10개 창의 CSS Grid 배치 (방사형 hub-and-spoke). */
export const WINDOWS: WindowDef[] = [
  { windowId: "C01", titleKo: "글로벌 매크로·금리·환율", gridArea: "C01" },
  { windowId: "C02", titleKo: "지정학·국방·통상", gridArea: "C02" },
  { windowId: "C03", titleKo: "AI·반도체·패키징", gridArea: "C03" },
  { windowId: "C04", titleKo: "에너지·전력망·원전", gridArea: "C04" },
  { windowId: "C05", titleKo: "조선·해운·자동차·로봇", gridArea: "C05" },
  { windowId: "C06", titleKo: "2차전지·신소재·화학", gridArea: "C06" },
  { windowId: "C07", titleKo: "바이오·헬스케어·K-소비", gridArea: "C07" },
  { windowId: "C08", titleKo: "금융·지주·밸류업", gridArea: "C08" },
  { windowId: "C09", titleKo: "DART 공시·실적", gridArea: "C09" },
  { windowId: "C10", titleKo: "토스 수급·호가", gridArea: "C10" },
];

/**
 * 100개 셀 카탈로그 (config/cell_catalog.json 1:1 전사).
 * polarityHint: 카탈로그 polarity_rule의 전형적 강도 — 백엔드 미연결 오프라인 데모 렌더에만 사용.
 */
export const CELL_CATALOG: CellCatalogEntry[] = [
  // C01 글로벌 매크로
  { cellId: "C01-01", windowId: "C01", titleKo: "Fed·FOMC", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C01-02", windowId: "C01", titleKo: "미 10년/2년 금리", isMineShield: false, polarityHint: -0.1 },
  { cellId: "C01-03", windowId: "C01", titleKo: "원/달러(USD/KRW)", isMineShield: false, polarityHint: -0.3 },
  { cellId: "C01-04", windowId: "C01", titleKo: "미 CPI/PCE/고용", isMineShield: false, polarityHint: 0.05 },
  { cellId: "C01-05", windowId: "C01", titleKo: "DXY·엔화", isMineShield: false, polarityHint: -0.15 },
  { cellId: "C01-06", windowId: "C01", titleKo: "한은 금리·국고채", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C01-07", windowId: "C01", titleKo: "미 선물(NDX/SPX)", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C01-08", windowId: "C01", titleKo: "VIX·신용스프레드", isMineShield: false, polarityHint: -0.35 },
  { cellId: "C01-09", windowId: "C01", titleKo: "BTC 리스크심리", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C01-10", windowId: "C01", titleKo: "채권·달러·인버스", isMineShield: false, polarityHint: -0.05 },
  // C02 지정학
  { cellId: "C02-01", windowId: "C02", titleKo: "중동·호르무즈", isMineShield: false, polarityHint: -0.3 },
  { cellId: "C02-02", windowId: "C02", titleKo: "러-우·유럽 재무장", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C02-03", windowId: "C02", titleKo: "미-중·대만", isMineShield: false, polarityHint: -0.25 },
  { cellId: "C02-04", windowId: "C02", titleKo: "미 관세·USTR 제재", isMineShield: false, polarityHint: -0.45 },
  { cellId: "C02-05", windowId: "C02", titleKo: "한반도·동북아", isMineShield: false, polarityHint: -0.1 },
  { cellId: "C02-06", windowId: "C02", titleKo: "K-방산 수주", isMineShield: false, polarityHint: 0.5 },
  { cellId: "C02-07", windowId: "C02", titleKo: "사이버보안·드론", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C02-08", windowId: "C02", titleKo: "희토류·핵심광물 통제", isMineShield: false, polarityHint: -0.4 },
  { cellId: "C02-09", windowId: "C02", titleKo: "글로벌 물류 병목", isMineShield: false, polarityHint: -0.2 },
  { cellId: "C02-10", windowId: "C02", titleKo: "재건·인프라 복구", isMineShield: false, polarityHint: 0.25 },
  // C03 AI·반도체
  { cellId: "C03-01", windowId: "C03", titleKo: "엔비디아·SOXX", isMineShield: false, polarityHint: 0.5 },
  { cellId: "C03-02", windowId: "C03", titleKo: "HBM·DRAM 가격", isMineShield: false, polarityHint: 0.55 },
  { cellId: "C03-03", windowId: "C03", titleKo: "파운드리·TSMC", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C03-04", windowId: "C03", titleKo: "AI 서버·데이터센터", isMineShield: false, polarityHint: 0.45 },
  { cellId: "C03-05", windowId: "C03", titleKo: "온디바이스·CXL", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C03-06", windowId: "C03", titleKo: "전공정 장비·소재", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C03-07", windowId: "C03", titleKo: "후공정·유리기판", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C03-08", windowId: "C03", titleKo: "낸드·eSSD", isMineShield: false, polarityHint: 0.35 },
  { cellId: "C03-09", windowId: "C03", titleKo: "AI SW·클라우드", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C03-10", windowId: "C03", titleKo: "빅테크 CapEx", isMineShield: false, polarityHint: 0.3 },
  // C04 에너지·전력
  { cellId: "C04-01", windowId: "C04", titleKo: "초고압 변압기·전력망", isMineShield: false, polarityHint: 0.45 },
  { cellId: "C04-02", windowId: "C04", titleKo: "대형 원전 수주", isMineShield: false, polarityHint: 0.4 },
  { cellId: "C04-03", windowId: "C04", titleKo: "SMR·핵융합", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C04-04", windowId: "C04", titleKo: "유가(WTI)·정유", isMineShield: false, polarityHint: -0.25 },
  { cellId: "C04-05", windowId: "C04", titleKo: "천연가스·LNG", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C04-06", windowId: "C04", titleKo: "태양광·풍력", isMineShield: false, polarityHint: -0.1 },
  { cellId: "C04-07", windowId: "C04", titleKo: "ESS·스마트그리드", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C04-08", windowId: "C04", titleKo: "구리·비철금속", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C04-09", windowId: "C04", titleKo: "금·은 안전자산", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C04-10", windowId: "C04", titleKo: "곡물·식량·비료", isMineShield: false, polarityHint: 0.05 },
  // C05 조선·해운·자동차
  { cellId: "C05-01", windowId: "C05", titleKo: "LNG·친환경 선박", isMineShield: false, polarityHint: 0.45 },
  { cellId: "C05-02", windowId: "C05", titleKo: "미 해군 MRO·특수선", isMineShield: false, polarityHint: 0.4 },
  { cellId: "C05-03", windowId: "C05", titleKo: "선박엔진·기자재", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C05-04", windowId: "C05", titleKo: "해상운임(SCFI/BDI)", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C05-05", windowId: "C05", titleKo: "완성차·북미판매", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C05-06", windowId: "C05", titleKo: "자율주행·전장", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C05-07", windowId: "C05", titleKo: "우주항공·위성·UAM", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C05-08", windowId: "C05", titleKo: "철도·건설기계", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C05-09", windowId: "C05", titleKo: "휴머노이드·로봇", isMineShield: false, polarityHint: 0.35 },
  { cellId: "C05-10", windowId: "C05", titleKo: "항공·여행", isMineShield: false, polarityHint: 0.1 },
  // C06 2차전지
  { cellId: "C06-01", windowId: "C06", titleKo: "리튬·니켈·코발트", isMineShield: false, polarityHint: -0.2 },
  { cellId: "C06-02", windowId: "C06", titleKo: "북미/유럽 EV 판매", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C06-03", windowId: "C06", titleKo: "배터리 셀 가동률", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C06-04", windowId: "C06", titleKo: "양극/음극/전해질", isMineShield: false, polarityHint: -0.15 },
  { cellId: "C06-05", windowId: "C06", titleKo: "전고체·실리콘음극", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C06-06", windowId: "C06", titleKo: "LFP·ESS 전지", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C06-07", windowId: "C06", titleKo: "폐배터리 리사이클", isMineShield: false, polarityHint: 0.05 },
  { cellId: "C06-08", windowId: "C06", titleKo: "테슬라·글로벌 OEM", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C06-09", windowId: "C06", titleKo: "석유화학 스프레드", isMineShield: false, polarityHint: -0.1 },
  { cellId: "C06-10", windowId: "C06", titleKo: "첨단 특수소재", isMineShield: false, polarityHint: 0.1 },
  // C07 바이오·소비
  { cellId: "C07-01", windowId: "C07", titleKo: "FDA 승인·임상", isMineShield: false, polarityHint: 0.35 },
  { cellId: "C07-02", windowId: "C07", titleKo: "빅파마 기술수출", isMineShield: false, polarityHint: 0.5 },
  { cellId: "C07-03", windowId: "C07", titleKo: "비만치료(GLP-1)", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C07-04", windowId: "C07", titleKo: "ADC·면역항암", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C07-05", windowId: "C07", titleKo: "시밀러·CDMO 수주", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C07-06", windowId: "C07", titleKo: "의료AI·미용기기", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C07-07", windowId: "C07", titleKo: "K-뷰티 화장품 수출", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C07-08", windowId: "C07", titleKo: "K-푸드 북미/유럽", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C07-09", windowId: "C07", titleKo: "엔터·게임 흥행", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C07-10", windowId: "C07", titleKo: "면세·인바운드 소비", isMineShield: false, polarityHint: 0.05 },
  // C08 금융·밸류업
  { cellId: "C08-01", windowId: "C08", titleKo: "은행·금융지주", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C08-02", windowId: "C08", titleKo: "증권(거래대금·NXT)", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C08-03", windowId: "C08", titleKo: "보험·주주환원", isMineShield: false, polarityHint: 0.15 },
  { cellId: "C08-04", windowId: "C08", titleKo: "저PBR 지주·밸류업", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C08-05", windowId: "C08", titleKo: "자사주 소각·배당", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C08-06", windowId: "C08", titleKo: "상법·세제·정책", isMineShield: false, polarityHint: 0.1 },
  { cellId: "C08-07", windowId: "C08", titleKo: "건설·부동산 PF", isMineShield: false, polarityHint: -0.25 },
  { cellId: "C08-08", windowId: "C08", titleKo: "통신·유틸리티", isMineShield: false, polarityHint: 0.05 },
  { cellId: "C08-09", windowId: "C08", titleKo: "M&A·행동주의", isMineShield: false, polarityHint: 0.2 },
  { cellId: "C08-10", windowId: "C08", titleKo: "MSCI·KOSPI200 편입", isMineShield: false, polarityHint: 0.15 },
  // C09 DART 공시
  { cellId: "C09-01", windowId: "C09", titleKo: "어닝 서프라이즈", isMineShield: false, polarityHint: 0.55 },
  { cellId: "C09-02", windowId: "C09", titleKo: "단일판매·공급계약", isMineShield: false, polarityHint: 0.5 },
  { cellId: "C09-03", windowId: "C09", titleKo: "신규시설 투자", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C09-04", windowId: "C09", titleKo: "특허·국책과제", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C09-05", windowId: "C09", titleKo: "무증·액면분할", isMineShield: false, polarityHint: 0.05 },
  { cellId: "C09-06", windowId: "C09", titleKo: "유증·CB·BW (지뢰)", isMineShield: true, polarityHint: -0.8 },
  { cellId: "C09-07", windowId: "C09", titleKo: "관리·감사의견 (차단)", isMineShield: true, polarityHint: -0.9 },
  { cellId: "C09-08", windowId: "C09", titleKo: "블록딜·오버행 (주의)", isMineShield: false, polarityHint: -0.5 },
  { cellId: "C09-09", windowId: "C09", titleKo: "목표가 상향", isMineShield: false, polarityHint: 0.4 },
  { cellId: "C09-10", windowId: "C09", titleKo: "관세청 10/20일 수출", isMineShield: false, polarityHint: 0.2 },
  // C10 토스 수급
  { cellId: "C10-01", windowId: "C10", titleKo: "NXT 장전 거래대금 급증", isMineShield: false, polarityHint: 0.4 },
  { cellId: "C10-02", windowId: "C10", titleKo: "시초가 눌림 지지", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C10-03", windowId: "C10", titleKo: "외국인 순매수 전환", isMineShield: false, polarityHint: 0.45 },
  { cellId: "C10-04", windowId: "C10", titleKo: "기관 연속 순매수", isMineShield: false, polarityHint: 0.4 },
  { cellId: "C10-05", windowId: "C10", titleKo: "프로그램 매수", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C10-06", windowId: "C10", titleKo: "체결강도 120%+", isMineShield: false, polarityHint: 0.45 },
  { cellId: "C10-07", windowId: "C10", titleKo: "거래대금 3x+ 폭증", isMineShield: false, polarityHint: 0.35 },
  { cellId: "C10-08", windowId: "C10", titleKo: "과매도 VWAP 회복", isMineShield: false, polarityHint: 0.25 },
  { cellId: "C10-09", windowId: "C10", titleKo: "대장→2등주 확산", isMineShield: false, polarityHint: 0.3 },
  { cellId: "C10-10", windowId: "C10", titleKo: "단기 과열 경보", isMineShield: false, polarityHint: -0.35 },
];

/** cellId → 카탈로그 항목 인덱스 (O(1) 조회). */
export const CELL_BY_ID: ReadonlyMap<string, CellCatalogEntry> = new Map(
  CELL_CATALOG.map((c) => [c.cellId, c]),
);

/** KST 시장 타임라인 페이즈. */
export type MarketPhase = "PRE_OPEN" | "ACTIVE" | "LOCKED" | "EOD_FLAT" | "SCORED" | "CLOSED";

export const PHASE_LABEL_KO: Record<MarketPhase, string> = {
  PRE_OPEN: "PRE_OPEN (장전 준비)",
  ACTIVE: "ACTIVE (장중)",
  LOCKED: "LOCKED 15:10 (신규 지정 잠금)",
  EOD_FLAT: "EOD_FLAT 15:20 (전량 현금화)",
  SCORED: "SCORED 15:35 (전진 채점 완료)",
  CLOSED: "CLOSED (장외)",
};

/** 4Hz 미만 dirty-cell diff 틱 (설계서 §5.6-5). */
export interface CockpitTick {
  type: "cockpit:tick";
  tick_seq: number;
  ts_ms: number;
  kst_phase: MarketPhase;
  dart_fail_closed: boolean;
  dirty_cells: string[];
  watchlist_alert: { ticker: string; level: string; message_ko: string } | null;
  picks_ref: string;
}
