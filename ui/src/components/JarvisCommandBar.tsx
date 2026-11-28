import type { ConnectorsSummary, ScorecardResponse } from "../api/types";
import type { ReactNode } from "react";

export function CommandTelemetryBar({ children, scorecard, summary, onScore, onHealth, scoreError }: {
  children: ReactNode;
  scorecard: ScorecardResponse | null;
  summary?: ConnectorsSummary;
  onScore: () => void;
  onHealth: () => void;
  scoreError?: boolean;
}): JSX.Element {
  const score = scorecard?.summary;
  const health = summary?.total ? summary : undefined;
  return <section className="command-telemetry-bar" data-testid="command-telemetry-bar" data-flow-mask="text" aria-label="상황 지표">
    <div data-testid="telemetry-situation">{children}</div>
    <button type="button" data-testid="telemetry-scorecard" onClick={onScore}>
      <span className="telemetry-label">전진 채점</span>
      <strong className="scorecard-summary" data-testid="scorecard-summary">{score?.total_scored ?
        `적중 ${score.hit_rate_pct.toFixed(1)}%` : scoreError ? "조회 실패" : "채점 대기"}</strong>
      <small>{score?.total_scored ? `${score.total_scored}건 · 평균 ${score.avg_return_pct.toFixed(2)}%` : "완료 " + (score?.total_scored ?? "—") + "건"}</small>
    </button>
    <button type="button" data-testid="telemetry-health" data-flow-mask="text" onClick={onHealth}>
      <span className="telemetry-label">커넥터 헬스</span>
      <strong data-testid="connector-health-summary" data-flow-mask="text">검증 {health?.verified_live_ok ?? "—"}/{health?.total ?? "—"} · 오류 {health?.error_count ?? "—"}</strong>
      <small>키 대기 {health?.waiting_key ?? "—"}</small>
    </button>
  </section>;
}
