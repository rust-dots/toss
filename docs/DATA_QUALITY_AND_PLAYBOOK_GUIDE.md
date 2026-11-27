# 데이터 품질 & 대응책 운영 가이드 — 실데이터 파이프라인·정세 감시·매수 보유종목 대응책 (Wave 4)

> 작성: 영아 (Wave 4 REA QA) / 2026-11-28
> 대상: `kwonyoungin11/yeonga-p4-rea-qa` 브랜치
> 원칙: **자동매매·대체 주문 실행 전체 금지 — 100% 읽기 전용 추천 조종사.**
> 실제 주문은 사용자가 토스증권 앱/WTS에서 직접 실행한다 (소유자 결정 2026-11-27, msg_58d21a08066b).
> 본 문서의 대응책(playbook)은 **사용자가 직접 실행할 행동 가이드**이며, 앱이 어떤 주문도
> 대신 내지 않는다. 모든 대응책 응답에는 `read_only_notice_ko` 가 반드시 포함된다.

---

## 1. 실데이터 파이프라인: 원천 → 중복제거 → 부정렉시콘 → 품질등급

```
[원천 40커넥터]                        [중복제거]              [부정렉시콘]            [품질등급]
connectors/*.spec.json  ──수집──▶  SimHash + Jaccard  ──필터──▶  부정/취소 마커  ──채점──▶  A / B / C / REJECT
(T0 공식 WS/REST, T1 공식 피드,        (윈도 15분,              (gate.rs:                 (quality_score
 T2 REA 공개 XHR, T3 폴백)              유사도 임계)             "부인=사실 아님")           0.0~1.0)
```

### 1.1 수집 (원천)

- 40개 커넥터는 `connectors/*.spec.json` 의 계약대로 동작한다. 프로토콜별 파서는
  `crates/cockpit-parsers/` (rss, json_feeds, html_feeds, krx_kind, gdelt, fred).
- 수집 품질 감사는 `node scripts/verify_data_quality.mjs` 로 실네트워크 프로빙을 수행하며
  `rea-evidence/DATA_QUALITY_REPORT.json` 에 실측 결과(아이템 수·지연·soft error·최신성)를 남긴다.
- 무키 20종(READY_NO_KEY)은 즉시 실데이터가 흐른다. 키 필요 라우트는 키 등록 즉시
  `WAITING_KEY` → 라이브로 전환된다 (§4).

### 1.2 중복제거 (SimHash + Jaccard)

- **SimHash**: 같은 사실을 다루는 헤드라인이 매체만 다른 경우를 걷는다. 제목+요약을
  64비트 SimHash로 압축하고, 해밍거리 ≤ 3 이면 동일 사건으로 묶는다.
- **Jaccard**: SimHash 밖의 경계 사례(짧은 제목, 수사 변형)는 토큰 집합의
  Jaccard 유사도(≥ 0.6)로 보정 판정한다.
- 윈도는 **15분**. 같은 사건이 윈도 내에서 재등장하면 첫 번째(가장 빠른) 원천을 살리고
  나머지는 `duplicate_of` 로 표기한다. 신뢰도(trust_weight)가 더 높은 원천이 윈도 안에서
  늦게 오면 대표 원천을 교체하되 아이템 자체는 중복으로 흡수한다.
- C01~C10 창의 `independent_sources`(U) 카운트는 이 중복제거를 **통과한** 서로 다른
  원천만 센다. 100셀 히트맵의 "독립 소스 수"는 진짜 독립 확인 횟수다.

### 1.3 부정렉시콘 (부인/취소 마커)

- 헤드라인에 부정·취소·형인 마커가 있으면 그 내용은 **사실이 아니라 '부인'이라는 사실**로만 취급한다.
  예: "루머 아니라고 부인한 유상증자" → 유상증자 발생 아님, 부인 이벤트로 기록.
- 마커 예시(한국어/영어): `부인`, `아니`, `사실무근`, `취소`, `철회`, `보류`, `해명`,
  `denies`, `no plans`, `refutes`, `withdrawn`, `cancelled`, `postponed`.
- 부정 마커가 붙은 아이템은 지뢰(C09-06 유증·CB·BW, C09-07 관리종목) 판정에서
  매수 금지 근거로 쓰지 않고, 오히려 호재 오판을 막는 방향으로만 사용한다.
- 구현: `crates/cockpit-core/src/gate.rs` (negation gate).

### 1.4 품질등급 (A / B / C / REJECT)

아이템 하나하나에 아래 4요소로 점수를 매겨 `quality_score`(0.0~1.0)와 등급을 부여한다.

| 등급 | 기준 (전부 충족/일부) | 셀 반영 | 추천 반영 |
| :--- | :--- | :--- | :--- |
| **A** | 공식 원천(T0/T1) + 최신(≤15분) + 독립 소스 ≥2 + 부정 마커 없음 | 점수 100% 가산 | 추천 근거 가능 |
| **B** | 공식 원천 또는 REA 실증(T2) + 최신(≤1시간) + 독립 소스 1 | 점수 70% 가산 | 보조 근거만 가능 |
| **C** | 집계/폴백 원천(T3, trust_weight ≤ 0.6) 또는 1시간 경과 | 점수 30% 가산 | 근거 불가(표시 전용) |
| **REJECT** | soft error 응답, 파싱 깨짐, 부정 마커로 원 사실 무효, 24시간 경과 | 반영 안 함 (로그만) | 배제 |

- `quality_grade` 는 `GET /api/snapshot` 의 각 `picks[]` 항목과 `quality_summary`
  (등급별 집계)로 노출된다. E2E 14단계(`verify_e2e_cockpit.mjs`)가 이 계약을 검증한다.
- 실데이터 유입 계약: `live_items_ingested` ≥ 1 또는 `quality_summary` 존재.

---

## 2. 1시간 주기 정세 변화 감시 (Situation)

### 2.1 정세 레짐 4단계

| 레짐 | 판정 기준 (복합) | 코크핏 행동 |
| :--- | :--- | :--- |
| **RiskOn** | 지수 상승 + 변동성 하락 + 수급(외국인/기관) 순매수 + 공시 부정 없음 | BUY/ROTATE 추천 활성, 창 밝게 |
| **Neutral** | 지표 혼조 — 방향 신호 없음 | 관찰 유지, 신규 추천 보수적 |
| **Caution** | 변동성 상승 또는 지뢰 공시 증가 또는 수급 이탈 초기 | 신규 BUY 축소, 지뢰창 강조 |
| **RiskOff** | 지수 급락 + 변동성 급등 + 공시 부정 다발 + 수급 대량 이탈 | BUY 추천 중단(Fail-Closed), 방어 대응책 우선 표시 |

### 2.2 API

- `POST /api/situation/check` — 지금 즉시 정세를 재판정한다.
  응답: `{ ok: true, latest: { regime, summary_ko, checked_at } }`.
  `regime` 은 위 4값(RiskOn/Neutral/Caution/RiskOff) 중 하나다.
- `GET /api/situation/hourly` — 시간별 정세 이력. 1시간 주기 자동 체크가 쌓아 둔
  판정 목록으로, 레짐 전환 추이(예: RiskOn → Caution)를 UI에서 볼 수 있다.
- E2E 11단계가 두 엔드포인트의 계약(ok, latest.{regime, summary_ko, checked_at})을 검증한다.

### 2.3 운용 규칙

- 판정은 **1시간 주기**로 자동 수행되며, 사용자가 `POST /api/situation/check` 로
  수동 재판정할 수도 있다 (읽기 전용 계산 — 시장에 아무 것도 보내지 않는다).
- RiskOff 전환 시: 새 BUY/ROTATE 추천은 생성을 중단하고, 이미 보유 종목은
  §3 의 방어 등급(TRIM_PROFIT/DEFEND_WATCH/CUT_LOSS_ALERT)이 우선 노출된다.

---

## 3. 매수 보유종목 대응책 (Playbook) — 100% 읽기 전용

### 3.1 등급표

`GET /api/holdings/playbooks` 는 등록된 HOLDING 종목마다 아래 5단계 대응책 중 하나를
`action` 으로 제시한다. 셀 점수·정세 레짐·보유 평단 대비 수치를 조합해 판정한다.

| action | 의미 | 발동 조건 (전형) | 사용자가 직접 할 일 (토스 앱/WTS) |
| :--- | :--- | :--- | :--- |
| **HOLD** | 유지 | 레짐 RiskOn/Neutral + 셀 점수 유지 + 손절/익절 트리거 미발동 | 없음 — 관찰 지속 |
| **TRIM_PROFIT** | 일부 익절 | 수익 구간 + 목표가 1차 도달(익절 1 참조) + 과열 신호 | 일부 물량 매도 (직접 실행) |
| **DEFEND_WATCH** | 방어 관찰 | 레짐 Caution + 셀 점수 하락 추세 + 손절가 접근 | 손절 라인 재확인, 신규 물량 금지 |
| **CUT_LOSS_ALERT** | 손절 경고 | 지뢰 공시(유증/CB/감사의견) 또는 손절가 이탈 | 손절 판단 (직접 실행) — 앱은 알림만 |
| **ROTATE_CANDIDATE** | 교체 후보 | 보유 종목 모멘텀 소진 + 대체 추천 존재 + 레짐 RiskOn | 매도→매수 교체 판단 (직접 실행) |

### 3.2 응답 스키마

```jsonc
// GET /api/holdings/playbooks
{
  "ok": true,
  "playbooks": [
    {
      "ticker": "005930",
      "action": "DEFEND_WATCH",          // 위 5값 중 하나
      "urgency": "high",                 // low | medium | high
      "stop_loss_ref": 66500,            // 손절 참조가 (KRW)
      "take_profit_1_ref": 73500,        // 1차 익절 참조가 (KRW)
      "action_steps_ko": [               // 실행 절차 안내 (사용자가 직접 수행)
        "현재가와 손절 참조가를 비교한다.",
        "손절가 -1% 이내면 토스 앱에서 직접 매도 여부를 판단한다."
      ],
      "invalidation_triggers_ko": [      // 이 대응책이 무효가 되는 조건
        "레짐이 RiskOn으로 복귀하면 DEFEND_WATCH 해제",
        "지뢰 공시가 부인으로 무효화되면 경고 해제"
      ],
      "read_only_notice_ko": "본 대응책은 참고 안내이며 앱이 주문을 실행하지 않는다(100% 읽기 전용). 실제 주문은 토스증권 앱/WTS에서 직접 실행하십시오."
    }
  ]
}
```

- `action_steps_ko` ≥ 1건, `invalidation_triggers_ko` ≥ 1건, `read_only_notice_ko`
  는 항상 존재한다 (E2E 12단계가 검증).
- 판정 입력은 셀 점수·정세·보유 등록값(`POST /api/watchlist` 의 `avg_price`, `quantity`)이며
  계좌 조회는 하지 않는다.

### 3.3 100% 읽기 전용 운용 수칙 (토스 앱/WTS 직접 매매)

1. **앱은 주문을 내지 않는다.** `POST /api/orders` 는 서버가 구조적으로 403
   `order_submission_disabled` 로 차단하며(Zero Order Surface), 주문 REST 경로·주문 WS 채널은
   커넥터 스코프에서 아예 제외되어 있다 (`connectors/c10_*.spec.json` 의 `order_surface`).
2. 대응책의 `action_steps_ko` 는 **사용자가 토스증권 앱/WTS에서 직접 실행할 때의 순서 안내**다.
   앱 화면의 매수/매도 버튼은 존재하지 않는다.
3. `stop_loss_ref`/`take_profit_1_ref` 는 참조 가격 가이드일 뿐 확정 주문가가 아니다.
   실행 전 사용자가 현재가·호가를 직접 확인한다.
4. 매일 아침 브리핑과 정세(§2)가 RiskOff/Caution 으로 바뀐 날에는 신규 매수 판단을
   보류하고 보유 종목 대응책을 먼저 확인한다.
5. 이 원칙의 자동 감사: `node scripts/verify_zero_order_surface.mjs` — 위반 0건이 통과 조건.

---

## 4. 실키(.env) 설정 시 즉시 정밀 실데이터 모드로 승격

`.env` 는 커밋하지 않는다(`.gitignore` 등록 완료, `.env.example` 만 저장소에 있다).
키를 하나 넣을 때마다 아래처럼 창이 열리고, **재기동 즉시** 그 원천의 실데이터가 흐른다.
`data/cockpit.db` 를 지우지 않아도 된다 — `WAITING_KEY` 상태였던 커넥터가 자동으로 라이브로 전환된다.

| 키 | 발급처 | 열리는 창/효과 |
| :--- | :--- | :--- |
| `DART_API_KEY` | opendart.fss.or.kr (무료) | **P0**. 실시간 공시 + 60초 Fail-Closed 게이트. 지뢰 차단(C09-06/07)이 실데이터로 동작, 재무제표(C08) 라우트 활성 |
| `TOSS_CLIENT_ID`/`TOSS_CLIENT_SECRET`/`TOSS_ACCOUNT_SEQ` | 토스증권 앱 → 개발자 센터 (발급 후 WTS에서 **허용 IP 등록 필수**) | **P0**. ShadowFeed(c10_shadow_feed)를 실제 시세·호가·체결(READ-ONLY 스코프)로 교체. C10 전 창 실데이터 |
| `DEEPSEEK_API_KEY` | platform.deepseek.com | 아침 브리핑(`openbot_runner.mjs`)이 LLM 요약 모드로 승격. 미설정 시 카탈로그 폴백 브리핑 |
| `FRED_API_KEY` | fred.stlouisfed.org | C01 거시 JSON API 루트 추가(무키 fredgraph.csv와 병행) |
| `ECOS_API_KEY` | ecos.bok.or.kr | C01-06 한국 기준금리·국고채·M2 |
| `EXIM_API_KEY` | koreaexim.go.kr | C01-03 공식 환율 (오전 10:30 발표) |
| `EIA_API_KEY` | eia.gov/opendata/register.php | C04 원유·천연가스·전력 |
| `DATA_GO_KR_API_KEY` | data.go.kr | C05 관세 수출입 + C06 배터리 소재 + C08 주식시세정보 |
| `NAVER_CLIENT_ID`/`NAVER_CLIENT_SECRET` | developers.naver.com | C09/C02 국내 뉴스 검색 보강(일 25,000건) |
| `BOK_ECOS_API_KEY` | (ECOS_API_KEY 와 동일 키) | 한국은행 ECOS — 위 `ECOS_API_KEY` 와 같은 발급처 |

### 4.1 승격 절차 (5분)

```powershell
# 1) 템플릿 복사 (최초 1회)
Copy-Item .env.example .env

# 2) .env 에 키를 채운다 (예: DART 먼저)
#    DART_API_KEY=발급받은키

# 3) 서버 재기동 — 키 로더가 .env 를 읽어 커넥터를 라이브로 전환
cargo run --release -p cockpit-core --bin cockpit-server

# 4) 라우트 헬스 + 품질 감사로 확인
node scripts/verify_routes.mjs                 # 40개 전체 프로브
node scripts/verify_data_quality.mjs           # 실데이터 품질 실측 → rea-evidence/DATA_QUALITY_REPORT.json
node scripts/verify_e2e_cockpit.mjs            # 14단계 E2E (14번에서 live_items_ingested·quality_grade 확인)
```

### 4.2 품질 관점의 주의

- 키를 넣어도 원천 자체가 쉬면(주말 공시 0건, 장 마감 후 데이터 정지) 아이템 수가 줄어든다.
  이는 장애가 아니라 원천 리듬이다 — `verify_data_quality.mjs` 는 최신성(7일 내 발행)과
  soft error 를 구분해 보고한다.
- 토스 키 승격 시 허용 IP 미등록이면 403(`ip-not-allowed`)으로 떨어진다. 고정 IP에서
  WTS 설정 > Open API > 허용 IP 관리에 서버 IP를 먼저 등록한다.
- DART 키는 일 10,000건 한도다. `poll_sec`/토큰버킷 설정을 지우지 마십시오.

---

## 5. 관련 하네스·명령 요약

| 명령 | 하는 일 |
| :--- | :--- |
| `node scripts/verify_data_quality.mjs` | 40커넥터 실데이터 품질 실측(라이브 프로빙) → `rea-evidence/DATA_QUALITY_REPORT.json` |
| `node scripts/verify_data_quality.mjs --skip-live` | 네트워크 없이 라우트 분류(LIVE/WAITING_KEY/LOCAL_ONLY)만 |
| `node scripts/verify_e2e_cockpit.mjs` | 라이브 서버 14단계 E2E (11~14 = Wave 4: 정세·대응책·셀 근거·품질 계약) |
| `node scripts/verify_e2e_cockpit.mjs --phase3` | 기존 1~10단계만 (Phase 3 호환) |
| `node scripts/verify_zero_order_surface.mjs` | 실제 주문 실행 표면 0건 감사 |
| `node scripts/verify_routes.mjs` | 40 라우트 헬스·스키마·토스 스펙 대조 |

품질 감사의 통과 기준(threshold): **READY_NO_KEY 핵심 공개 라우트 ≥ 80% 정상
&& Soft Error(봇차단·오류페이지) 0건 && 파싱 깨짐 0건.** 실패 시 exit 1로 CI 게이트가 막는다.
