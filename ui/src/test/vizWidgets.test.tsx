/**
 * Wave 7A 시각 위젯.
 * 경계값(null·0·NaN·Infinity), 가격 기하, 페이지 클램프, 입력 요소 부재.
 */

import { fireEvent, render, screen } from "@testing-library/react";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import type { ConnectorHealthEntry, SectorShift } from "../api/types";
import {
  CompactPager,
  ConnectorStatusRibbon,
  PriceRangeGauge,
  RegimeThermometer,
  SectorMomentumBars,
  WinRateDonut,
  finitePrice,
  formatRatio,
  formatSignedPct,
  movePct,
  pageWindow,
  priceDomain,
  pricePos,
  riskRewardRatio,
} from "../components/VizWidgets";

const EM = "\u2014";
const EN = "\u2013";

function shift(over: Partial<SectorShift> & Pick<SectorShift, "category" | "delta_score">): SectorShift {
  return { avg_score: 0.5, bias: over.delta_score > 0 ? "UP" : over.delta_score < 0 ? "DOWN" : "FLAT", ...over };
}

function connector(over: Partial<ConnectorHealthEntry> = {}): ConnectorHealthEntry {
  return {
    site_id: "site",
    category: "C01",
    domain: "example.com",
    protocol: "HTTPS",
    tier: "T1_OFFICIAL_FEED",
    circuit_state: "CLOSED",
    latency_ms: 12,
    token_bucket: { capacity: 10, remaining: 10, refill_per_min: 10 },
    env_keys_ok: true,
    missing_env_keys: [],
    ...over,
  };
}

describe("가격 도우미", () => {
  it("finitePrice 는 양수 유한값만 남긴다", () => {
    expect(finitePrice(71500)).toBe(71500);
    expect(finitePrice(0.01)).toBe(0.01);
    expect(finitePrice(null)).toBeNull();
    expect(finitePrice(undefined)).toBeNull();
    expect(finitePrice(0)).toBeNull();
    expect(finitePrice(-10)).toBeNull();
    expect(finitePrice(Number.NaN)).toBeNull();
    expect(finitePrice(Number.POSITIVE_INFINITY)).toBeNull();
    expect(finitePrice(Number.NEGATIVE_INFINITY)).toBeNull();
  });

  it("movePct 는 퍼센트 포인트이고 0·비정상 입력은 null 이다", () => {
    expect(movePct(100, 110)).toBe(10);
    expect(movePct(100, 90)).toBe(-10);
    expect(movePct(100, 100)).toBe(0);
    expect(movePct(71500, 78000)).toBeCloseTo(9.090909, 4);
    expect(movePct(0, 100)).toBeNull();
    expect(movePct(null, 100)).toBeNull();
    expect(movePct(100, null)).toBeNull();
    expect(movePct(Number.NaN, 100)).toBeNull();
    expect(movePct(100, Number.POSITIVE_INFINITY)).toBeNull();
  });

  it("riskRewardRatio 는 정렬된 양수 구간에서만 보상/위험을 낸다", () => {
    expect(riskRewardRatio(100, 80, 150)).toBe(2.5);
    expect(riskRewardRatio(71500, 68200, 78000)).toBeCloseTo(6500 / 3300, 6);
    expect(riskRewardRatio(100, 150, 50)).toBeNull();
    expect(riskRewardRatio(100, 100, 150)).toBeNull();
    expect(riskRewardRatio(100, 80, 100)).toBeNull();
    expect(riskRewardRatio(0, 0, 0)).toBeNull();
    expect(riskRewardRatio(null, 80, 150)).toBeNull();
    expect(riskRewardRatio(100, Number.NaN, 150)).toBeNull();
    expect(riskRewardRatio(100, 80, Number.POSITIVE_INFINITY)).toBeNull();
  });

  it("formatSignedPct / formatRatio 는 NaN% 를 만들지 않는다", () => {
    expect(formatSignedPct(10)).toBe("+10.0%");
    expect(formatSignedPct(-4.62)).toBe("-4.6%");
    expect(formatSignedPct(0)).toBe("0.0%");
    expect(formatSignedPct(-0)).toBe("0.0%");
    expect(formatSignedPct(null)).toBe(EM);
    expect(formatSignedPct(undefined)).toBe(EM);
    expect(formatSignedPct(Number.NaN)).toBe(EM);
    expect(formatSignedPct(Number.POSITIVE_INFINITY)).toBe(EM);
    expect(formatSignedPct(Number.NEGATIVE_INFINITY)).toBe(EM);
    expect(formatRatio(2.5)).toBe("2.50");
    expect(formatRatio(1.969696)).toBe("1.97");
    expect(formatRatio(0)).toBe(EM);
    expect(formatRatio(-1)).toBe(EM);
    expect(formatRatio(null)).toBe(EM);
    expect(formatRatio(Number.NaN)).toBe(EM);
    expect(formatRatio(Number.POSITIVE_INFINITY)).toBe(EM);
    expect(formatSignedPct(10)).not.toContain("NaN");
    expect(formatRatio(0)).not.toContain("NaN");
  });

  it("priceDomain / pricePos 는 양수 유한 가격만 쓰고 끝을 클램프한다", () => {
    expect(priceDomain([])).toBeNull();
    expect(priceDomain([null, 0, -3, Number.NaN, Number.POSITIVE_INFINITY])).toBeNull();
    expect(priceDomain([40])).toEqual({ min: 40, max: 40 });
    expect(pricePos(40, { min: 40, max: 40 })).toBe(50);
    expect(priceDomain([50, null, 150, 0])).toEqual({ min: 50, max: 150 });
    expect(pricePos(50, { min: 50, max: 150 })).toBe(0);
    expect(pricePos(100, { min: 50, max: 150 })).toBe(50);
    expect(pricePos(150, { min: 50, max: 150 })).toBe(100);
    expect(pricePos(10, { min: 50, max: 150 })).toBe(0);
    expect(pricePos(999, { min: 50, max: 150 })).toBe(100);
    expect(pricePos(0, { min: 50, max: 150 })).toBeNull();
    expect(pricePos(100, null)).toBeNull();
    expect(pricePos(Number.NaN, { min: 50, max: 150 })).toBeNull();
  });
});

describe("PriceRangeGauge", () => {
  it("stop < entry < target 이면 구간을 채우고 마커와 통계를 둔다", () => {
    const { container } = render(
      <PriceRangeGauge stop={50} entry={100} current={125} target={150} stretch={200} />,
    );
    const gauge = container.querySelector(".viz-gauge");
    expect(gauge?.getAttribute("aria-label") ?? "").toContain("참고 가격 범위");
    expect(gauge?.classList.contains("compact")).toBe(false);
    const span = container.querySelector(".viz-gauge-span");
    expect(span).toHaveAttribute("data-geometry", "ordered");
    expect(span).toHaveStyle({ left: "0%", width: "66.6667%" });
    expect(container.querySelector(".marker-stop")).toHaveStyle({ left: "0%" });
    expect(container.querySelector(".marker-entry")).toHaveStyle({ left: "33.3333%" });
    expect(container.querySelector(".marker-current")).toHaveStyle({ left: "50%" });
    expect(container.querySelector(".marker-target")).toHaveStyle({ left: "66.6667%" });
    expect(container.querySelector(".marker-stretch")).toHaveStyle({ left: "100%" });
    const stats = container.querySelector(".viz-gauge-stats");
    expect(stats?.textContent).toContain("목표 +50.0%");
    expect(stats?.textContent).toContain("손절 -50.0%");
    expect(stats?.textContent).toContain("R:R 1.00");
    expect(stats?.textContent).not.toMatch(/NaN|Infinity/);
  });

  it("역전 기하·null·0·NaN·Infinity 는 채우지 않고 대시를 보여 준다", () => {
    const { container, rerender } = render(<PriceRangeGauge stop={150} entry={100} target={50} />);
    expect(container.querySelector(".viz-gauge-span")).toHaveAttribute("data-geometry", "inverted");
    expect(container.querySelector(".viz-gauge-span")?.getAttribute("style") ?? "").not.toContain("width");
    expect(container.querySelector(".marker-stop")).toBeTruthy();
    expect(container.querySelector(".marker-current")).toBeNull();
    expect(container.querySelector(".marker-stretch")).toBeNull();
    expect(container.querySelector(".viz-gauge-stats")?.textContent).toContain(`R:R ${EM}`);
    expect(container.querySelector(".viz-gauge-stats")?.textContent).toContain("목표 -50.0%");

    rerender(<PriceRangeGauge stop={null} entry={null} target={null} />);
    expect(container.querySelector(".viz-gauge-marker")).toBeNull();
    expect(container.querySelector(".viz-gauge-span")).toHaveAttribute("data-geometry", "inverted");
    expect(container.querySelector(".viz-gauge-stats")?.textContent).toBe(`목표 ${EM} 손절 ${EM} R:R ${EM}`);

    rerender(<PriceRangeGauge stop={0} entry={Number.NaN} current={Number.POSITIVE_INFINITY} target={-5} stretch={0} compact />);
    expect(container.querySelector(".viz-gauge")?.classList.contains("compact")).toBe(true);
    expect(container.querySelector(".viz-gauge-marker")).toBeNull();
    expect(container.querySelector(".viz-gauge-stats")?.textContent).not.toMatch(/NaN|Infinity/);
    expect(container.querySelector(".viz-gauge-stats")?.textContent).toContain(EM);
  });
});

describe("RegimeThermometer", () => {
  it("네 단계를 그리고 현재 국면에만 active 와 aria-current 를 둔다", () => {
    const { container } = render(<RegimeThermometer regime="RISK_ON" prevRegime="NEUTRAL" />);
    const thermo = container.querySelector(".viz-thermometer");
    expect(thermo).toHaveAttribute("role", "img");
    expect(thermo?.getAttribute("aria-label")).toContain("RISK_ON");
    expect(thermo?.getAttribute("aria-label")).toContain("NEUTRAL");
    const segs = [...container.querySelectorAll(".viz-thermo-seg")];
    expect(segs.map((seg) => seg.textContent)).toEqual(["RISK_OFF", "CAUTION", "NEUTRAL", "RISK_ON"]);
    expect(container.querySelector('[data-testid="regime-badge"]')).toBeNull();
    const active = container.querySelector(".viz-thermo-seg.active");
    expect(active?.textContent).toBe("RISK_ON");
    expect(active).toHaveAttribute("aria-current", "true");
    expect(container.querySelectorAll("[aria-current='true']")).toHaveLength(1);
    expect(container.querySelector(".viz-thermo-seg.prev")?.textContent).toBe("NEUTRAL");
  });

  it("알 수 없는 국면과 null 은 활성 세그먼트가 없다", () => {
    const { container, rerender } = render(<RegimeThermometer regime={null} />);
    expect(container.querySelector(".viz-thermometer")).toHaveAttribute("aria-label", "국면 정보 없음");
    expect(container.querySelector(".active")).toBeNull();
    expect(container.querySelector("[aria-current]")).toBeNull();
    rerender(<RegimeThermometer regime="SIDEWAYS" prevRegime="NOPE" />);
    expect(container.querySelector(".active")).toBeNull();
    expect(container.querySelector(".prev")).toBeNull();
  });
});

describe("SectorMomentumBars", () => {
  it("비어 있으면 해당 없음을 보여 준다", () => {
    const { container } = render(<SectorMomentumBars shifts={[]} />);
    expect(container.querySelector(".empty-hint")?.textContent).toBe("해당 없음");
    expect(container.querySelector(".viz-sector-bars")).toBeNull();
  });

  it("C01..C10 을 맞추고 빠진 창은 흐리게, 추가 코드는 뒤에 둔다", () => {
    const { container } = render(
      <SectorMomentumBars
        shifts={[
          shift({ category: "C03", avg_score: 0.64, delta_score: 0.18, bias: "UP" }),
          shift({ category: "C02", avg_score: 0.38, delta_score: -0.12, bias: "DOWN" }),
          shift({ category: "C08", avg_score: 0.3, delta_score: 0, bias: "FLAT" }),
          shift({ category: "C12", avg_score: 0.2, delta_score: -0.05, bias: "DOWN" }),
          shift({ category: "C03", avg_score: 0.7, delta_score: 0.18, bias: "UP" }),
        ]}
      />,
    );
    const labels = [...container.querySelectorAll(".viz-sector-label")].map((el) => el.textContent);
    expect(labels.slice(0, 10)).toEqual([
      "C01 +0", "C02 -12", "C03 +18", "C04 +0", "C05 +0",
      "C06 +0", "C07 +0", "C08 +0", "C09 +0", "C10 +0",
    ]);
    expect(labels[10]).toBe("C12 -5");
    expect(container.textContent).toContain("C03 +18");
    const rows = [...container.querySelectorAll(".viz-sector-row")];
    expect(rows).toHaveLength(11);
    expect(rows[0]).toHaveAttribute("data-missing", "true");
    expect(rows[2]).not.toHaveAttribute("data-missing");
    expect(rows[0]).toHaveStyle({ opacity: "0.4" });
    expect(container.querySelectorAll(".viz-sector-fill")).toHaveLength(11);
    const fills = [...container.querySelectorAll(".viz-sector-fill")];
    expect(fills[1]?.classList.contains("side-down")).toBe(true);
    expect(fills[1]).toHaveStyle({ left: "38%", width: "12%" });
    expect(fills[2]?.classList.contains("side-up")).toBe(true);
    expect(fills[2]).toHaveStyle({ left: "50%", width: "18%" });
    expect(fills[7]?.classList.contains("side-flat")).toBe(true);
    expect(container.querySelector(".viz-sector-bars")).toHaveStyle({ gridTemplateColumns: "1fr 1fr" });
  });
});

describe("WinRateDonut", () => {
  it("적중·미적중 호와 가운데 숫자를 그리고 NaN dash 는 없다", () => {
    const { container } = render(<WinRateDonut hitRatePct={66.666} hits={2} misses={1} pending={false} />);
    const svg = container.querySelector("svg");
    expect(svg).toHaveAttribute("width", "64");
    expect(svg).toHaveAttribute("height", "64");
    expect(svg).toHaveAttribute("aria-hidden", "true");
    expect(svg?.querySelector(".viz-donut-hit")).toHaveAttribute("stroke", "var(--signal-green, #2fd48a)");
    expect(svg?.querySelector(".viz-donut-miss")).toHaveAttribute("stroke", "var(--signal-red, #ff5470)");
    for (const circle of svg?.querySelectorAll("circle") ?? []) {
      const dash = circle.getAttribute("stroke-dasharray");
      if (dash != null) expect(dash).not.toMatch(/NaN|Infinity/);
    }
    expect(screen.getByTestId("kpi-hit-rate").textContent).toBe("66.7%");
  });

  it("채점 대기·0건·비정상 적중률은 회색 궤도만 남긴다", () => {
    const { container, rerender } = render(<WinRateDonut hitRatePct={50} hits={1} misses={1} pending />);
    expect(screen.getByTestId("kpi-hit-rate").textContent).toBe("채점 대기");
    expect(container.querySelector(".viz-donut-hit")).toBeNull();
    expect(container.querySelector(".viz-donut-miss")).toBeNull();
    expect(container.querySelector(".viz-donut-track")).toHaveAttribute("stroke", "var(--text-muted, #7d8796)");

    rerender(<WinRateDonut hitRatePct={0} hits={0} misses={0} pending={false} />);
    expect(screen.getByTestId("kpi-hit-rate").textContent).toBe("0.0%");
    expect(container.querySelectorAll("circle")).toHaveLength(1);

    rerender(<WinRateDonut hitRatePct={null} hits={0} misses={0} pending={false} />);
    expect(screen.getByTestId("kpi-hit-rate").textContent).toBe(EM);
    rerender(<WinRateDonut hitRatePct={Number.NaN} hits={3} misses={1} pending={false} />);
    expect(screen.getByTestId("kpi-hit-rate").textContent).toBe(EM);
    expect(container.querySelector("[stroke-dasharray]")?.getAttribute("stroke-dasharray")).not.toMatch(/NaN/);
  });
});

describe("ConnectorStatusRibbon", () => {
  it("키 누락을 회로 상태보다 먼저, 나머지는 한 버킷에만 넣는다", () => {
    const { container } = render(
      <ConnectorStatusRibbon
        dartFailClosed
        connectors={[
          connector({ site_id: "a", circuit_state: "CLOSED", env_keys_ok: true }),
          connector({ site_id: "b", circuit_state: "CLOSED", env_keys_ok: true }),
          connector({ site_id: "c", circuit_state: "HALF_OPEN", env_keys_ok: true }),
          connector({ site_id: "d", circuit_state: "OPEN", env_keys_ok: true }),
          connector({ site_id: "e", circuit_state: "OPEN", env_keys_ok: false, missing_env_keys: ["EIA_API_KEY"] }),
          connector({ site_id: "f", circuit_state: "CLOSED", env_keys_ok: false, missing_env_keys: ["FRED_API_KEY"] }),
        ]}
      />,
    );
    const legend = container.querySelector(".viz-conn-legend")?.textContent ?? "";
    expect(legend).toContain("OK CLOSED 2");
    expect(legend).toContain("HALF_OPEN 1");
    expect(legend).toContain("OPEN 1");
    expect(legend).toContain("KEY 누락 2");
    const ribbon = container.querySelector(".viz-conn-ribbon");
    expect(ribbon).toHaveAttribute("data-dart-fail-closed", "true");
    expect(ribbon?.classList.contains("dart-fail-closed")).toBe(true);
    const segs = [...container.querySelectorAll(".viz-conn-seg")];
    expect(segs.map((seg) => seg.getAttribute("data-bucket"))).toEqual(["OK_CLOSED", "HALF_OPEN", "OPEN", "KEY_MISSING"]);
    expect(segs.map((seg) => (seg as HTMLElement).style.flexGrow)).toEqual(["2", "1", "1", "2"]);
    expect(segs.every((seg) => (seg as HTMLElement).style.flexBasis === "0px")).toBe(true);
    const sum = segs.reduce((acc, seg) => acc + Number((seg as HTMLElement).style.flexGrow), 0);
    expect(sum).toBe(6);
  });

  it("빈 목록은 0 으로 범례를 그린다", () => {
    const { container } = render(<ConnectorStatusRibbon connectors={[]} />);
    expect(container.querySelector(".viz-conn-ribbon")).toHaveAttribute("data-dart-fail-closed", "false");
    expect(container.querySelector(".viz-conn-legend")?.textContent).toBe(
      "OK CLOSED 0 · HALF_OPEN 0 · OPEN 0 · KEY 누락 0",
    );
  });
});

describe("pageWindow / CompactPager", () => {
  it("요청 페이지를 [1, totalPages] 로 클램프한다", () => {
    expect(pageWindow(0, 10, 4)).toEqual({ page: 1, totalPages: 1, rangeStart: 0, rangeEnd: 0, totalItems: 0 });
    expect(pageWindow(-8, 10, 2).totalItems).toBe(0);
    expect(pageWindow(25, 10, 1)).toEqual({ page: 1, totalPages: 3, rangeStart: 1, rangeEnd: 10, totalItems: 25 });
    expect(pageWindow(25, 10, 2)).toEqual({ page: 2, totalPages: 3, rangeStart: 11, rangeEnd: 20, totalItems: 25 });
    expect(pageWindow(25, 10, 3)).toEqual({ page: 3, totalPages: 3, rangeStart: 21, rangeEnd: 25, totalItems: 25 });
    expect(pageWindow(25, 10, 99).page).toBe(3);
    expect(pageWindow(25, 10, 0).page).toBe(1);
    expect(pageWindow(25, 10, -4).page).toBe(1);
    expect(pageWindow(25, 10, Number.NaN).page).toBe(1);
    expect(pageWindow(25, 10, Number.POSITIVE_INFINITY).page).toBe(1);
    expect(pageWindow(10, 0, 3)).toMatchObject({ page: 3, totalPages: 10, rangeStart: 3, rangeEnd: 3 });
    expect(pageWindow(10, -2, 1)).toMatchObject({ page: 1, totalPages: 10, rangeStart: 1, rangeEnd: 1 });
    expect(pageWindow(10, Number.NaN, Number.NaN)).toMatchObject({ page: 1, totalPages: 10, rangeStart: 1, rangeEnd: 1 });
    expect(pageWindow(1, 10, 5)).toEqual({ page: 1, totalPages: 1, rangeStart: 1, rangeEnd: 1, totalItems: 1 });
  });

  it("이전·다음 버튼만 있고 범위를 보여 주며 끝에서는 이동하지 않는다", () => {
    const onPage = vi.fn();
    const windowed = pageWindow(25, 10, 2);
    const { container, rerender } = render(<CompactPager {...windowed} onPage={onPage} />);
    const nav = screen.getByRole("navigation", { name: "페이지" });
    expect(nav.classList.contains("compact-pager")).toBe(true);
    const buttons = nav.querySelectorAll("button");
    expect(buttons).toHaveLength(2);
    expect(buttons[0]?.getAttribute("type")).toBe("button");
    expect(buttons[1]?.getAttribute("type")).toBe("button");
    expect(buttons[0]?.textContent).toBe("◀");
    expect(buttons[1]?.textContent).toBe("▶");
    expect(container.querySelector(".pager-count")?.textContent).toBe("2 / 3");
    expect(container.querySelector(".pager-range")?.textContent).toBe(`11${EN}20 / 25`);
    fireEvent.click(buttons[0]!);
    fireEvent.click(buttons[1]!);
    expect(onPage).toHaveBeenNthCalledWith(1, 1);
    expect(onPage).toHaveBeenNthCalledWith(2, 3);

    rerender(<CompactPager {...pageWindow(25, 10, 1)} label="추천 페이지" onPage={onPage} />);
    const first = screen.getByRole("navigation", { name: "추천 페이지" });
    fireEvent.click(first.querySelectorAll("button")[0]!);
    expect(onPage).toHaveBeenCalledTimes(2);
    expect(first.querySelectorAll("button")[0]).toBeDisabled();

    rerender(<CompactPager {...pageWindow(25, 10, 3)} onPage={onPage} />);
    const last = screen.getByRole("navigation", { name: "페이지" });
    fireEvent.click(last.querySelectorAll("button")[1]!);
    expect(onPage).toHaveBeenCalledTimes(2);
    expect(last.querySelectorAll("button")[1]).toBeDisabled();
    expect(last.querySelector(".pager-range")?.textContent).toBe(`21${EN}25 / 25`);
  });
});

describe("읽기 전용 불변식", () => {
  it("여섯 위젯 모두 form·input·select·dialog 가 없다", () => {
    const { container } = render(
      <div>
        <PriceRangeGauge stop={80} entry={100} current={110} target={140} stretch={160} compact />
        <RegimeThermometer regime="CAUTION" prevRegime="RISK_OFF" />
        <SectorMomentumBars shifts={[shift({ category: "C03", delta_score: 0.18 })]} />
        <WinRateDonut hitRatePct={100} hits={4} misses={0} pending={false} />
        <ConnectorStatusRibbon connectors={[connector()]} dartFailClosed={false} />
        <CompactPager {...pageWindow(4, 2, 1)} onPage={() => undefined} />
      </div>,
    );
    expect(container.querySelector("form, input, select")).toBeNull();
    expect(container.querySelector("[role='dialog']")).toBeNull();
    expect(container.textContent).not.toMatch(/NaN/);
    expect(container.textContent).toContain("C03 +18");
  });

  it("위젯 소스에 금지 문자열과 backdrop-filter 가 없다", () => {
    const src = readFileSync(join(__dirname, "../components/VizWidgets.tsx"), "utf8");
    for (const forbidden of [
      "주문 실행",
      "매수하기",
      "매도하기",
      "주문 수량",
      "체결 버튼",
      "TOSS LIMIT",
      "1-CLICK ROTATE",
      "backdrop-filter",
      'data-testid="regime-badge"',
    ]) {
      expect(src.includes(forbidden), forbidden).toBe(false);
    }
    expect(src).not.toMatch(/<input|<form|<select|role="dialog"/);
  });
});
