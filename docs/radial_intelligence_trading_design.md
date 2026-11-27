# Radial Intelligence Trading Design (마스터 설계서 v2.0)

> [!IMPORTANT]
> **핵심 설계 철학 — Source-First & Human-in-the-Loop (비자동매매 조종석)**  
> 1. **정보원 선행 확보**: 주식을 움직이는 전 세계·국내 공식 정보원(API · RSS · 공시 · 수급)을 먼저 전수 매핑하고 **REA MCP**로 각 사이트 연결 구조를 파악한 뒤, **그 실제 유입 데이터로 10×10 = 100개 히트맵을 구동**합니다.  
> 2. **비자동매매 (당일 매수 지정)**: 봇이 임의로 자동 주문하지 않습니다. 바깥 10개 분야 히트맵이 중앙 **`[사용자]` 구역**과 양방향으로 상호작용하며, **오늘 매수할 저평가 국내주식**과 **장중 정세 급변 갈아타기 대상**을 근거·가격대·Jev 판정과 함께 명확히 지정해 줍니다.  
> 3. **백테스트 환상 배제 · 당일 완결**: 과거 차트 과최적화를 버리고 **실시간 전진 채점(Forward Scoring)**과 **당일 완결(`15:20` 이전 현금화, 오버나잇 0%)**을 원칙으로 합니다.

---

## 1. UI 목업 & 방사형(Radial Hub-and-Spoke) 구조

### 1.1 완성 UI 목업 (Tauri Frosted Glassmorphism)
![방사형 10x10 히트맵 조종석 목업](/home/kwon/.gemini/antigravity/brain/b87f2021-63f8-4b86-86e2-873e3fdcbabb/radial_cockpit_mockup_1795778195269.jpg)

### 1.2 사용자 원안 스케치
![사용자 구상도](/home/kwon/.gemini/antigravity/brain/b87f2021-63f8-4b86-86e2-873e3fdcbabb/.user_uploaded/media_1795777703975_3d08ddf9.png)

### 1.3 전체 데이터 흐름도 (Source-First → 10×10 히트맵 → 중앙 사용자 구역)

```mermaid
flowchart TB
    subgraph SRC["0. 주식을 움직이는 전 세계·국내 마스터 정보원 (REA MCP 스키마 해부)"]
        direction LR
        S1["글로벌 매크로: FRED · BOK ECOS · 수출입은행 · Yahoo"]
        S2["정세·공시: GDELT 2.0 · SEC EDGAR · Open DART · KRX KIND"]
        S3["산업·수출·임상: EIA · TrendForce · openFDA · ClinicalTrials · 관세청"]
        S4["국내속보·수급: 인포맥스/한경/매경 · 네이버API · KRX · 토스 KRX+NXT WS"]
    end

    subgraph CORE["1. Rust 수집 · 중복차단 · 수렴 엔진 (단일 SQLite WAL)"]
        DEDUP["eTLD+1 + 통신사 전재 제거 + 64-bit SimHash/Jaccard (30m TTL)"]
        GATE["Open DART 60초 Fail-Closed + 소스별 Token Bucket"]
    end

    subgraph OUTER["2. 외곽 10개 분야 창 × 각 10셀 = 100개 컬러 히트맵"]
        H1["C01 매크로"]
        H2["C02 지정학"]
        H3["C03 AI·반도체"]
        H4["C04 에너지·전력"]
        H5["C05 조선·자동차"]
        H6["C06 2차전지"]
        H7["C07 바이오·소비"]
        H8["C08 금융·밸류업"]
        H9["C09 DART 공시"]
        H10["C10 토스 수급"]
    end

    subgraph AI["3. OpenBot(DeepSeek) + Jev 판정"]
        BOT["새벽 리서치 + 이슈 해석 (원자적 JSON 브리지)"]
        JEV["Jev: 매수 / 매도 / 홀드 / 중립 · ROTATE · RISK_OFF"]
    end

    subgraph CENTER["4. 중앙 [사용자] 정보창 (Decision Cockpit)"]
        PICK["오늘 매수 지정 저평가주 #1~#3 + 갈아타기 후보"]
        ACT["TRACE FLOW(역추적) / TOSS LIMIT(사용자 승인 주문) / OCO"]
    end

    S1 & S2 & S3 & S4 --> DEDUP --> GATE --> OUTER
    OUTER -- "외곽→중앙 수렴(Bezier Flow Arcs)" --> AI --> CENTER
    CENTER -. "중앙→외곽 역추적 · Pin(2.0x)/Mute(0.0x) 재계산" .-> OUTER
```

---

## 2. 주식을 움직이는 마스터 정보원 지도 (`C01`~`C10` 1:1 매핑)

> [!TIP]
> **REA MCP(`rea-agents@latest`) 먼저 실행 원칙**: 히트맵을 그리기 전에 아래 각 사이트/공개 페이지의 실제 API·RSS·XHR·JSON 응답 구조를 REA MCP로 해부하여 **`connectors/<site_id>.spec.json`** 명세를 먼저 확정합니다. *(로그인·유료 페이월·봇차단 우회 및 토스증권 비공개 웹 스크래핑은 금지하고 합법적 공식 API·공개 RSS·공식 WS만 사용합니다.)*

| 대응 창 | 카테고리 | 주식을 움직이는 원천 데이터 & 사이트 | 수신 방식 | 비용 / 키 | 갱신 주기 |
| :---: | :--- | :--- | :--- | :---: | :---: |
| **C01** | **글로벌 매크로 · 금리 · 환율** | • **FRED API** (미 연준 금리·CPI·PCE·고용·국채금리)<br>• **한국은행 ECOS API** (기준금리·국고채·M2·물가)<br>• **한국수출입은행 Open API** (공식 환율)<br>• **Yahoo Finance / Investing.com RSS** (NDX/SPX/VIX/DXY/USDKRW/경제캘린더)<br>• **업비트/바이낸스 WS** (BTC 위험자산 심리) | REST JSON / RSS / WS | 무료 *(FRED·ECOS·수은 무료 키)* | 15초~1분 / 새벽 배치 |
| **C02** | **지정학 · 국방 · 통상 · 관세** | • **GDELT Project 2.0** (전 세계 100+언어 사건·감성 실시간 JSON API)<br>• **Reuters / AP / BBC / Al Jazeera** 공개 RSS<br>• **미 USTR·상무부·백악관 / 국방부·방위사업청** 공식 RSS | REST JSON / RSS | 무료 (인증 불필요) | 15~60초 |
| **C03** | **AI · 반도체 · 첨단 패키징** | • **SEC EDGAR** (`data.sec.gov` 8-K/10-Q·빅테크 CapEx·엔비디아/TSMC)<br>• **TrendForce 공식 RSS** (DRAM·HBM·NAND 가격/시장 리포트)<br>• **Yahoo Finance** (`SOXX`, `NVDA`, `TSM`, `MU`) · **Open DART** | REST JSON / Atom / RSS | 무료 (SEC User-Agent 헤더) | 30초 |
| **C04** | **에너지 · 전력망 · 원전 · 원자재** | • **미국 에너지정보청(EIA) Open API** (WTI·천연가스·전력망·신재생 재고/가격)<br>• **Yahoo Finance** (WTI/구리/금/은/곡물 선물)<br>• **LME 비철 요약 피드** · **한전/산업부 보도자료 RSS** | REST JSON / RSS | 무료 *(EIA 무료 키)* | 30~60초 |
| **C05** | **조선 · 해운 · 자동차 · 로봇** | • **상하이항운교류소 SCFI / BDI** 해운운임 공지·해운 RSS<br>• **관세청 품목별(HS코드) 수출입실적 API** (`data.go.kr` 선박/자동차/기계 수출)<br>• **Open DART** (단일판매·공급계약) · **SEC EDGAR** | REST / Open API / RSS | 무료 *(공공데이터포털 키)* | 일별/잠정치 + 실시간 공시 |
| **C06** | **2차전지 · 신소재 · 화학** | • **TrendForce EV·배터리 RSS** · **리튬/니켈 원자재 피드**<br>• **SEC EDGAR** (테슬라·글로벌 OEM 공시)<br>• **관세청 HS코드 API** (양극재·배터리 수출) · **Open DART** | RSS / REST JSON | 무료 | 30~60초 |
| **C07** | **바이오 · 헬스케어 · K-소비** | • **openFDA REST API** (신약 승인·의료기기 510k/PMA·리콜, 무료 일 12만 회)<br>• **ClinicalTrials.gov REST API v2** (글로벌 임상 1/2/3상 진행/결과)<br>• **관세청 HS코드 API** (K-뷰티·K-푸드 수출 잠정치) · **Open DART** | REST JSON | 무료 *(ClinicalTrials 무인증)* | 1~5분 / 실시간 |
| **C08** | **금융 · 지주 · 밸류업 · 정책** | • **KRX Open API / Data Marketplace** (PER·PBR·배당·밸류업·코스피200)<br>• **공공데이터포털 금융위 주식시세정보 API**<br>• **Open DART** (자사주 소각·배당·M&A) · **금융위/기재부 보도자료 RSS** | REST Open API / RSS | 무료 *(KRX·공공데이터 키)* | 일별 배치 + 실시간 공시 |
| **C09** | **국내 실시간 공시 · 실적 · 속보** | • **금감원 Open DART API** & **KRX KIND** 실시간 공시 *(유증·CB·관리 차단)*<br>• **네이버 뉴스 검색 Open API** (무료 공식)<br>• **연합인포맥스 · 한국경제 · 매일경제 · 이데일리 RSS**<br>• **관세청 10일·20일 수출 잠정치** *(참고: 토스 속보는 공식 API 미제공 → 1차 원천으로 대체)* | REST JSON / XML / RSS | 무료 *(DART·네이버 키)* | **5~15초** |
| **C10** | **실시간 수급 · 호가 · 차트 (KRX+NXT)** | • **토스증권 Open API REST + WebSocket** (`KRX+NXT` 통합 시세·호가·체결·본인주문·계좌)<br>• **KRX Open API** 일별 외국인·기관 순매수<br>• Phase 1 **ShadowFeed** *(토스 WS 본격 연동 전 시세 대체 어댑터)* | 공식 WS / REST | 토스 Open API 키 | **실시간 (`ms`)** |

---

## 3. 주식 수익 흐름 10 × 10 = 100 카테고리 히트맵 매트릭스

위 10개 대분류 창(`C01`~`C10`) 내부에는 각각 **2×5 격자의 10개 세부 카테고리(총 100개 실시간 히트맵 셀)**가 배치되어 유입 정보와 1:1로 매핑됩니다.

| 대분류 창 | 창 내부 10개 세부 카테고리 (셀 `#01 ~ #10`) | 주요 수익 흐름 연결 대상 |
| :--- | :--- | :--- |
| **C01. 글로벌 매크로 · 금리 · 환율** | `01` Fed·FOMC · `02` 미 10년/2년 금리 · `03` 원/달러(USD/KRW) · `04` 미 CPI/PCE/고용 · `05` DXY·엔화 · `06` 한은 금리·국고채 · `07` 미 선물(NDX/SPX) · `08` VIX·신용스프레드 · `09` BTC 리스크심리 · `10` 채권·달러·인버스 | 시장 전체 방향성(`RISK_ON` vs `RISK_OFF`), 수출주 vs 성장주 유불리 |
| **C02. 지정학 · 국방 · 통상 · 관세** | `01` 중동·호르무즈 · `02` 러-우·유럽 재무장 · `03` 미-중·대만 · `04` 미 관세·USTR 제재 · `05` 한반도·동북아 · `06` K-방산 수주 · `07` 사이버보안·드론 · `08` 희토류·핵심광물 통제 · `09` 글로벌 물류 병목 · `10` 재건·인프라 복구 | 방산/에너지/해운/건설기계 급변 갈아타기 또는 전면 현금화 경보 |
| **C03. AI · 반도체 · 첨단 패키징** | `01` 엔비디아·SOXX · `02` HBM·DRAM 가격 · `03` 파운드리·TSMC · `04` AI 서버·데이터센터 · `05` 온디바이스·CXL · `06` 전공정 장비·소재 · `07` 후공정·유리기판 · `08` 낸드·eSSD · `09` AI SW·클라우드 · `10` 빅테크 CapEx | 대형 반도체·소부장·전공정/후공정 저평가 순환매 |
| **C04. 에너지 · 전력망 · 원전 · 원자재** | `01` 초고압 변압기·전력망 · `02` 대형 원전 수주 · `03` SMR·핵융합 · `04` 유가(WTI)·정유 · `05` 천연가스·LNG · `06` 태양광·풍력 · `07` ESS·스마트그리드 · `08` 구리·비철금속 · `09` 금·은 안전자산 · `10` 곡물·식량·비료 | 전력기기·원전·정유/해운·비철 인플레 수혜 |
| **C05. 조선 · 해운 · 자동차 · 로봇** | `01` LNG·친환경 선박 · `02` 미 해군 MRO·특수선 · `03` 선박엔진·기자재 · `04` 해상운임(SCFI/BDI) · `05` 완성차·북미판매 · `06` 자율주행·전장 · `07` 우주항공·위성·UAM · `08` 철도·건설기계 · `09` 휴머노이드·로봇 · `10` 항공·여행 | 수주·환율·운임 연동 수출/산업재 대장주 |
| **C06. 2차전지 · 신소재 · 화학** | `01` 리튬·니켈·코발트 · `02` 북미/유럽 EV 판매 · `03` 배터리 셀 가동률 · `04` 양극/음극/전해질 · `05` 전고체·실리콘음극 · `06` LFP·ESS 전지 · `07` 폐배터리 리사이클 · `08` 테슬라·글로벌 OEM · `09` 석유화학 스프레드 · `10` 첨단 특수소재 | 원자재 반등·EV 보조금·ESS 수주 턴어라운드 |
| **C07. 바이오 · 헬스케어 · K-소비** | `01` FDA 승인·임상 · `02` 빅파마 기술수출 · `03` 비만치료(GLP-1) · `04` ADC·면역항암 · `05` 시밀러·CDMO 수주 · `06` 의료AI·미용기기 · `07` K-뷰티 화장품 수출 · `08` K-푸드 북미/유럽 · `09` 엔터·게임 흥행 · `10` 면세·인바운드 소비 | 수출 실적주·임상 모멘텀 저평가주 |
| **C08. 금융 · 지주 · 밸류업 · 정책** | `01` 은행·금융지주 · `02` 증권(거래대금·NXT) · `03` 보험·주주환원 · `04` 저PBR 지주·밸류업 · `05` 자사주 소각·배당 · `06` 상법·세제·정책 · `07` 건설·부동산 PF · `08` 통신·유틸리티 · `09` M&A·행동주의 · `10` MSCI·KOSPI200 편입 | **아침 저평가주 핵심 풀** (저PBR + 자사주/배당 촉매) |
| **C09. 국내 실시간 공시 · 실적 (DART)** | `01` 어닝 서프라이즈 · `02` 단일판매·공급계약 · `03` 신규시설 투자 · `04` 특허·국책과제 · `05` 무증·액면분할 · `06` 유증·CB·BW *(지뢰)* · `07` 관리·감사의견 *(차단)* · `08` 블록딜·오버행 *(주의)* · `09` 목표가 상향 · `10` 관세청 10/20일 수출 | **즉각적인 주가 촉매** 및 **지뢰 기업 자동 제외 방패** |
| **C10. 실시간 수급 · 호가 · 차트 (토스 WS)** | `01` NXT 장전 거래대금 급증 · `02` 시초가 눌림 지지 · `03` 외국인 순매수 전환 · `04` 기관 연속 순매수 · `05` 프로그램 매수 · `06` 체결강도 `>=120%` · `07` 거래대금 3x+ 폭증 · `08` 과매도 VWAP 회복 · `09` 대장→2등주 확산 · `10` 단기 과열 경보 | **실제 돈이 들어오는 종목 확인** (뉴스만 있고 수급 없는 가짜 신호 제거) |

### 3.1 `HeatmapCell` 공식 수식 및 색상 규격
- **핵심 점수 (`attention_score`)**:
  $$\text{attention\_score} = \operatorname{clamp}\Bigl(\bigl(0.4\cdot\min(\tfrac{U}{5},1) + 0.3\cdot\min(\tfrac{K}{3},1) + 0.3\cdot\min(\tfrac{V_{5\text{m}}}{3},1)\bigr)\cdot w_{\text{pin}},\; 0,\; 1\Bigr)$$
  - $U$: 30분 롤링 TTL 내 중복 도메인·통신사 전재를 제거한 **독립 출처 수**
  - $K$: 같은 이벤트/종목을 15분 내 공유하는 **서로 다른 대분류(`C01`~`C10`) 수**
  - $V_{5\text{m}}$: 최근 5분간 새로 합류한 독립 출처 수(**속보률**)
  - $w_{\text{pin}}$: 사용자 클릭 가중치(`0.0`=차단, `1.0`=기본, `2.0`=집중)
- **수렴 게이트 (설정 가능)**: Phase 1 `Shadow` 기본 **`U >= 2, K >= 2`** / 실전 `Live` 기본 **`U >= 4, K >= 2`** (또는 공식 공시 1개 + 독립 언론 2곳 이상).
- **색상 규칙 (`polarity` ∈ `[-1.0, +1.0]`)**:
  - `polarity >= +0.25`: **에메랄드 초록** (강세 호재)
  - `polarity <= -0.25`: **크림슨 빨강** (악재·유증·`RISK_OFF`)
  - 그 외 구간에서 `attention_score >= 0.30`: **노랑/주황** (대형 이슈 관심 급등), 미만은 어두운 유리.

---

## 4. 외곽 10개 히트맵 ↔ 중앙 `[사용자]` 구역 양방향 상호작용

| 상호작용 방향 | 트리거 (동작) | 화면 및 엔진의 실시간 반응 |
| :--- | :--- | :--- |
| **① 외곽 → 중앙<br>(수렴 & 교차 공명)** | 서로 다른 외곽 창(`C03 AI` + `C09 DART 수주` + `C10 수급`)에서 셀이 동시 점등($U, K$ 게이트 통과) | 공명 Bezier 흐름선(굵기=$U$, 속도=$V_{5\text{m}}$)이 중앙으로 수렴하며 **오늘 매수 지정 종목 & `JEV: BUY / ROTATE`** 를 즉시 갱신 |
| **② 중앙 → 외곽<br>(원인 역추적 `TRACE FLOW`)** | 사용자가 중앙 창에서 지정 종목 클릭 또는 `[TRACE FLOW]` 선택 | 배경을 낮추고 **해당 종목을 밀어 올린 원인 외곽 셀들**(`C03-01`, `C09-02`, `C10-06` 등)만 환하게 점등 및 역방향 연결 |
| **③ 중앙 보유 종목 → 외곽<br>(리스크 감시 연동)** | 사용자가 보유 중인 종목 포커스(`set_focus_holding`) | 그 종목에 취약한 외곽 위험 셀(`C01-03` 환율, `C02-04` 관세, `C09-06` 유증 등)에 경계 테두리 표시 → 붉어지면 즉시 `ROTATE / SELL` 경보 |
| **④ 외곽 → 중앙<br>(사용자 Pin / Mute 제어)** | 사용자가 바깥 특정 셀 클릭 → **집중(`Pin 2.0x`)** 또는 **차단(`Mute 0.0x`)** | 중앙 `[사용자]` 구역의 추천 필터와 Jev 판정이 **즉시 재계산**되어 사용자가 보고 싶은 흐름 중심 저평가주만 남김 |

---

## 5. EGM Goldfish 감사 반영: 6대 핵심 기술 방어 설계

설계 단계에서 독립 Goldfish 리뷰(`egm-design`, `egm-implementation-readiness`)가 지적한 모든 Blocker/Major 위험을 아키텍처에 반영했습니다.

1. **통신사 전재 기사 도배 차단 (`SyndicationDedup`)**: 단순 `도메인당 1표`만으로는 연합뉴스·뉴시스 전재 기사 15개에 속습니다. **`psl` eTLD+1 도메인 정규화 + `[연합뉴스]`/`(뉴시스)` 접두어 제거 + 64-bit 토큰 SimHash / Jaccard(`>= 0.75`)** 로 동일 보도를 한 클러스터로 묶은 뒤 30분 롤링 TTL 기준으로 $U$를 셉니다.
2. **SQLite 단일 쓰기 액터 + OpenBot 원자적 JSON 브리지**: OpenBot(`DeepSeek`) 외부 프로세스가 SQLite에 직접 쓰면 장 시작 시간대에 `SQLITE_BUSY` 잠금 충돌이 납니다. **OpenBot은 `data/openbot/briefing_YYYYMMDD.json` / `events/*.json`을 원자적으로 드롭**하고, **Rust 코어만 SQLite WAL(`busy_timeout=5000`) 단독 쓰기**를 담당합니다.
3. **Open DART 60초 Fail-Closed 신선도 게이트 + Token Bucket**: DART 일일 호출 한도(~10,000건) 고갈 및 장애 시 유증·CB 지뢰 종목 통과를 막기 위해 소스별 토큰 버킷을 두고, **DART 정상 갱신 경과 > 60초 시 신규 `BUY` 지정을 자동 중단(Fail-Closed)** 합니다. *(한국어 부정문 예: `"유상증자 루머 부인"` 오분류 방지도 렉시콘+OpenBot 2단 검증으로 처리)*
4. **토스증권 Open API 제약 & `1-CLICK ROTATE` 안전 상태 머신**:
   - 동시 WS 2연결 제한 · `180초` PING · `NXT` 장전 지정가 전용 · 공식 모의투자 제한 대응(**Phase 1 `Shadow` 필수**).
   - 장중 갈아타기(`OCO 취소 → 매도 체결 WS 확인 → 신규 매수 → OCO 재등록`)는 영속 상태 머신 + 멱등 키로 부분 체결 중단 복구를 지원합니다.
5. **Tauri 60fps 글래스모피즘 성능 최적화**: 100개 셀 모두에 `backdrop-filter: blur()`를 걸면 GPU가 끊깁니다. **블러는 바깥 10개 창 프레임 + 중앙 허브(총 11개)에만 적용**하고, Bezier 흐름선은 **단일 `<canvas>` 레이어**, Tauri IPC(`cockpit:tick`)는 **4Hz 이하 dirty-cell diff**로 전송합니다.
6. **표준 기술 계약 확정**:
   - **Cargo 워크스페이스**: `crates/cockpit-core`(100셀·중복제거·Jev·SQLite), `crates/cockpit-collector`(커넥터·OpenBot 브리지·TokenBucket), `src-tauri/`(Tauri v2 IPC), `ui/`(Vite+React+TS+Canvas).
   - **커넥터 명세(`connectors/*.spec.json`)**: `site_id`, `domain`, `protocol`, `url`, `poll_sec`, `trust_weight`, `auth_env`, `extractors`, `default_cells`, `token_bucket_per_min`.
   - **SQLite WAL 6테이블**: `raw_items`, `cell_state`, `openbot_briefings`, `jev_decisions`, `shadow_orders`, `cell_pins`.
   - **Tauri IPC 계약**: `cockpit:tick` 이벤트 + `set_cell_pin(cell_id, weight)`, `trace_ticker(code)`, `set_focus_holding(code)`, `submit_shadow_order(ticker, side, limit, oco)`.

---

## 6. 당일 매수 지정 & 장중 빠른 갈아타기 운용 타임라인 (KST)

| 시간대 | 담당 | 수행 내용 |
| :--- | :--- | :--- |
| **`05:30 ~ 07:30`** | **OpenBot (DeepSeek API)** | 미국장 마감·정세·DART 재무·수출입/임상 데이터 종합 → 지뢰 필터(시총 `3,000억+`, 거래대금 `200억+`, 유증/CB/3년적자 제외, `ATR >= 2.5%`) 통과한 저평가+촉매 후보 5~10종목 브리핑 JSON 생성 |
| **`07:45 ~ 08:50`** | **Rust 코어 + Jev + 중앙 창** | 중앙 `[사용자]` 구역에 **`TODAY'S DESIGNATED PICKS #1~#3`** 확정 표출(Jev 판정·적정 지정가·목표가·손절가). 사용자는 `[TRACE FLOW]` 확인 후 NXT 프리마켓/시초가 지정가 준비 |
| **`09:00 ~ 15:00`** | **10×10 히트맵 + Jev 감시** | 하루 몇 회 정예 매매 원칙. 외곽 정세(`C02/C04`)·공시(`C09`) 급변 + 토스 수급(`C10`) 공명 시 중앙에 `ROTATE`(거래세 0% 섹터 ETF 또는 시총 1조+ 대장주) 또는 `RISK_OFF`(현금화) 표출 |
| **`15:10 ~ 15:20`** | **당일 완결 타임락 (`EOD Flat`)** | `15:10` 신규 매수 제안 잠금 · `15:18` 청산 알림/원클릭 정리 → `15:20` 이전 전량 현금화(오버나잇 0%) · `15:35` Jev 당일 판단 전진 채점 기록 |

---

## 7. Source-First 4단계 구축 로드맵 (Phase 0 → Phase 3)

| 단계 | 목표 | 핵심 산출물 |
| :--- | :--- | :--- |
| **Phase 0<br>(정보원·스키마 선행)** | 주식을 움직이는 모든 정보원 확보 + **REA MCP**로 사이트별 연결 구조 해부 완료 | 무료 API 키 발급 체크리스트 + 전 사이트 `connectors/*.spec.json` 명세 + `config/ticker_cell_map.json` |
| **Phase 1<br>(코어·100셀·조종석 UI)** | `rust-project-init` 워크스페이스 구축 + 100셀 히트맵·중복배제·Fail-Closed 게이트 + Tauri 글래스 UI + OpenBot(DeepSeek) + Jev(Shadow) | `crates/cockpit-core`, `crates/cockpit-collector`, `src-tauri/`, `ui/` (60fps 인터랙티브 조종석) |
| **Phase 2<br>(토스증권 WS 실연동)** | 토스증권 `KRX+NXT` 실시간 시세·계좌 잔고·1클릭 지정가 + `OCO` + 갈아타기 상태 머신 + EOD 정리 연동 | 공식 API 스펙 기반 실거래 어댑터 (Shadow 통과 후 사용자 승인 주문) |
| **Phase 3<br>(확장·전진 채점)** | 추가 전문 사이트(해운·원자재·산업지표) REA MCP 증설 및 Jev 당일 지정 적중률·수익률 누적 리포트 | 전진 검증 스코어카드 + 커넥터 자동 헬스 대시보드 |

---

## 8. 바로 시작하기 전 최종 확인 2가지

이 마스터 설계서(v2.0)를 승인해 주시면, **Phase 0(정보원 커넥터 명세 · API 키 설정 템플릿) + Phase 1(`rust-project-init` 워크스페이스 · `cockpit-core` · `cockpit-collector` · 인터랙티브 10×10 글래스 UI 프로토타입)** 생성에 바로 착수하겠습니다.

1. **프로젝트 폴더 위치**: `/home/kwon/toss-radial-cockpit` (Rust + Tauri) 및 `/home/kwon/openbot` (DeepSeek 리서치 워커) 경로로 새로 생성할까요? *(현재 `/mnt/c/Users/권을/Documents/up`은 WSL에서 접근 불가 상태입니다.)*
2. **우선 착수 순서**: 위 설계대로 **Phase 0(마스터 정보원 커넥터 명세 + REA MCP 연결 구조 표준화) + Phase 1(10×10 히트맵·중복제거 코어·글래스 조종석 UI)** 부터 순차 구축할까요?
