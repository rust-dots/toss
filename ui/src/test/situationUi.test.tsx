/**
 * Wave 4 종합상황실 UI 렌더링 검사.
 * - 정보 품질 배지 · [매수 기록] 읽기 전용 폼 · 보유종목 대응책(플레이북)
 * - 정세 변화 1H 탭 (regime 배지 · 셀 변화 · 섹터 모멘텀 · 타임라인)
 */

import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { EvidenceStrip, HoldingsTab, SituationTab } from "../components/HubTabs";
import { KospiPrimePicks } from "../components/KospiPrimePicks";
import { demoSectorDesk } from "../api/demo";
import type {
  EvidenceHeadline,
  HoldingPlaybook,
  HourlySituationResponse,
  RecommendedPickView,
} from "../api/types";

function mkPick(over: Partial<RecommendedPickView> = {}): RecommendedPickView {
  return {
    rank: 1,
    ticker: "005930",
    name_ko: "삼성전자",
    jev_verdict: "BUY",
    cause_cells: ["C03-02"],
    risk_cells: ["C01-03"],
    ref_entry: 71500,
    ref_target: 78000,
    ref_stop: 68200,
    score: 0.9,
    ...over,
  };
}

function mkPlaybook(over: Partial<HoldingPlaybook> = {}): HoldingPlaybook {
  return {
    holding_id: "p1",
    ticker: "005930",
    name_ko: "삼성전자",
    kind: "HOLDING",
    avg_entry_price: 71500,
    current_price_ref: 73400,
    quantity: 20,
    pnl_pct: 2.66,
    action: "HOLD_TREND",
    urgency: "LOW",
    stop_loss_ref: 68200,
    take_profit_1_ref: 78000,
    take_profit_2_ref: 82000,
    alert_level: "WATCH",
    risk_cells_alerting: [],
    bullish_cells_lit: [],
    hourly_situation_impact_ko: "1H 국면 RISK_ON 유지",
    invalidation_triggers_ko: ["환율 1,420원 상회"],
    action_steps_ko: ["추세 유지", "1차 익절 검토", "손절 라인 준수"],
    evidence_headlines: [],
    replace_candidate: null,
    read_only_notice_ko: "토스 앱/WTS 매수 체결 수동 기록",
    ...over,
  };
}

function renderHoldings(over: Partial<Parameters<typeof HoldingsTab>[0]> = {}): void {
  render(
    <HoldingsTab
      picks={[mkPick()]}
      holdings={[]}
      onSaveHolding={async () => true}
      onRemoveHolding={async () => true}
      onSetFocus={async () => true}
      holdingBusy={false}
      holdingError={null}
      watchAlert={null}
      playbooks={[]}
      onReviewSell={vi.fn()}
      {...over}
    />,
  );
}

function renderPicks(recommendation = mkPick()): void {
  render(<KospiPrimePicks pickMode="actionable" picks={[{ stock: demoSectorDesk().active_sector_stocks[0], recommendation, evidence: [] }]}
    emptyReason="관망" onSelect={vi.fn()} onTrace={vi.fn()} onEvidence={vi.fn()} />);
}

describe("정보 품질 배지", () => {
  it("quality 메타가 있으면 품질 배지를 렌더링한다 (품질 A 85점 · U4 · 공식근거)", () => {
    renderPicks(mkPick({ quality_score: 85, quality_grade: "A", independent_sources_u: 4, cross_window_k: 3, official_source_backed: true }));
    const badge = screen.getByTestId("quality-badge-005930");
    expect(badge.textContent).toContain("품질 A 85점");
    expect(badge.textContent).toContain("U4");
    expect(badge.textContent).toContain("K3");
    expect(badge.textContent).toContain("공식근거");
  });

  it("quality 메타가 없으면 배지를 숨긴다", () => {
    renderPicks();
    expect(screen.queryByTestId("quality-badge-005930")).toBeNull();
  });
});

describe("[매수 기록] 읽기 전용 기록 폼", () => {
  it("기록 버튼에 수동 체결 기록 안내가 함께 표시된다", () => {
    renderHoldings();
    expect(screen.getByTestId("record-btn-005930").textContent).toContain("매수 기록");
    expect(screen.getByText("토스 앱/WTS 매수 체결 수동 기록")).toBeTruthy();
  });

  it("버튼 클릭 시 평균매수가/수량 폼이 열리고 기록을 제출한다", () => {
    const onSaveHolding = vi.fn(async () => false);
    renderHoldings({ onSaveHolding });
    fireEvent.click(screen.getByTestId("record-btn-005930"));
    const price = screen.getByLabelText("평균매수가(원)") as HTMLInputElement;
    const qty = screen.getByLabelText("수량") as HTMLInputElement;
    fireEvent.change(price, { target: { value: "71500" } });
    fireEvent.change(qty, { target: { value: "10" } });
    fireEvent.click(screen.getByTestId("record-submit-005930"));
    expect(onSaveHolding).toHaveBeenCalledWith({
      ticker: "005930", name_ko: "삼성전자", kind: "HOLDING", avg_price: 71500, quantity: 10, notes: "",
    });
  });
});

describe("보유·관리 종목 대응책 (플레이북)", () => {
  it("액션 배지·수익률·참고가·3단계·무효화 조건을 렌더링한다", () => {
    renderHoldings({ playbooks: [mkPlaybook()] });
    const card = screen.getByTestId("playbook-005930");
    expect(card.textContent).toContain("추세 유지");
    expect(card.textContent).toContain("+2.66%");
    fireEvent.click(card.querySelector(".playbook-head")!);
    expect(card.textContent).toContain("71,500");
    expect(card.textContent).toContain("78,000");
    expect(card.textContent).toContain("대응 3단계");
    expect(card.textContent).toContain("무효화 조건");
    expect(card.textContent).toContain("환율 1,420원 상회");
    expect(card.textContent).toContain("1H 정세 영향");
  });

  it("교체 검토 플레이북은 교체 후보를 표시한다", () => {
    renderHoldings({
      playbooks: [
        mkPlaybook({
          action: "REPLACE_REVIEW",
          urgency: "HIGH",
          replace_candidate: { ticker: "000660", name_ko: "SK하이닉스", reason_ko: "강도 우위" },
        }),
      ],
    });
    const card = screen.getByTestId("playbook-005930");
    expect(card.textContent).toContain("교체 검토");
    fireEvent.click(card.querySelector(".playbook-head")!);
    expect(card.textContent).toContain("SK하이닉스");
  });
});

describe("선택 셀 원천 근거 스트립", () => {
  it("선택 셀이 없으면 렌더링하지 않는다", () => {
    renderHoldings();
    expect(document.querySelector("[data-testid='evidence-strip']")).toBeNull();
  });

  it("선택 셀의 근거 헤드라인(외부 링크·출처·품질)을 최대 3건 표시한다", () => {
    const evidence: EvidenceHeadline[] = [0, 1, 2, 3].map((i) => ({
      site_id: `site${i}`,
      title: `헤드라인 ${i}`,
      url: `https://example.com/${i}`,
      published_at: null,
      route_tier: "T1_OFFICIAL_FEED",
      quality_score: 60 + i,
      polarity: 0.2,
    }));
    render(<EvidenceStrip selectedCell="C03-02" evidence={evidence} />);
    const strip = document.querySelector("[data-testid='evidence-strip']")!;
    expect(strip.textContent).toContain("C03-02");
    expect(strip.textContent).toContain("헤드라인 0");
    expect(strip.querySelectorAll("a")).toHaveLength(3); // 최대 3건
  });
});

describe("정세 변화 1H 탭", () => {
  const situation: HourlySituationResponse = {
    ok: true,
    latest: {
      checked_at: "2026-11-27T01:00:00Z",
      kst_hour_bucket: "10:00",
      regime: "RISK_ON",
      prev_regime: "NEUTRAL",
      regime_changed: true,
      lit_cells_count: 8,
      avg_quality_score: 74,
      newly_lit: [{ cell_id: "C03-02", title_ko: "HBM·DRAM 가격", prev_score: 0.42, curr_score: 0.78, prev_polarity: 0.3, curr_polarity: 0.7, reason_ko: "현물가 상승" }],
      cooled_cells: [{ cell_id: "C01-08", title_ko: "VIX·신용스프레드", prev_score: 0.55, curr_score: 0.31, prev_polarity: -0.5, curr_polarity: -0.3, reason_ko: "진정" }],
      polarity_flipped: [{ cell_id: "C02-04", title_ko: "미 관세·USTR 제재", prev_score: 0.48, curr_score: 0.52, prev_polarity: -0.55, curr_polarity: 0.15, reason_ko: "완화" }],
      sector_shifts: [{ category: "C03", avg_score: 0.64, delta_score: 0.18, bias: "UP" }],
      holding_alerts_ko: ["삼성전자: 환율 셀 주의"],
      top_evidence: [{ site_id: "d", title: "주요 뉴스", url: "https://example.com", published_at: null, route_tier: "T0", quality_score: 90, polarity: 0.5 }],
      summary_ko: "반도체 창 점등 확대.",
    },
    history: [
      { checked_at: "2026-11-27T00:00:00Z", kst_hour_bucket: "09:00", regime: "NEUTRAL", regime_changed: false, summary_ko: "조용한 국면" },
      { checked_at: "2026-11-27T01:00:00Z", kst_hour_bucket: "10:00", regime: "RISK_ON", regime_changed: true, summary_ko: "점등 확대" },
    ],
  };

  it("regime 배지·요약·평균 품질을 렌더링한다", () => {
    render(<SituationTab situation={situation} />);
    expect(screen.getByTestId("regime-badge").textContent).toBe("RISK_ON");
    expect(screen.getByTestId("situation-summary").textContent).toContain("반도체 창 점등 확대");
    expect(screen.getByTestId("tab-situation").textContent).toContain("평균 품질 74점");
  });

  it("신규 점등·약화·극성 반전·섹터·타임라인·헤드라인을 렌더링한다", () => {
    render(<SituationTab situation={situation} />);
    const body = screen.getByTestId("tab-situation");
    expect(body.textContent).toContain("신규 점등 셀");
    expect(body.textContent).toContain("HBM·DRAM 가격");
    expect(body.textContent).toContain("약화/소등 셀");
    expect(body.textContent).toContain("VIX·신용스프레드");
    expect(body.textContent).toContain("극성 반전 셀");
    expect(body.textContent).toContain("C03 +18");
    expect(body.textContent).toContain("09:00");
    expect(body.textContent).toContain("주요 원천 헤드라인");
    expect(body.textContent).toContain("삼성전자: 환율 셀 주의");
  });

  it("latest가 null이면 빈 상태 안내를 표시한다", () => {
    render(<SituationTab situation={{ ok: true, latest: null, history: [] }} />);
    expect(screen.getByTestId("tab-situation").textContent).toContain("1H 정세 체크");
  });
});
