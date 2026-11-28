import { useState, type ComponentProps } from "react";
import type { CellCounts, CellPresentation } from "../api/types";
import { CELL_BY_ID } from "../data/cells";
import { HealthTab as ConnectorHealthTab } from "./HubTabs";
import { cellPresentationLabel } from "./RadialWindow";
import { CompactPager, pageWindow } from "./VizWidgets";

export function HealthTab({ counts, presentations, onOpenEvidence, ...connectorProps }: ComponentProps<typeof ConnectorHealthTab> & {
  counts: CellCounts;
  presentations: ReadonlyMap<string, CellPresentation>;
  onOpenEvidence: (cellId: string) => void;
}): JSX.Element {
  const [showErrors, setShowErrors] = useState(false);
  const [pageNumber, setPage] = useState(1);
  const errors = [...presentations].flatMap(([id, presentation]) => presentation.kind === "error" ? [{ id, presentation }] : []);
  const page = pageWindow(errors.length, 6, pageNumber);

  return <div className="health-panel">
    <div className="cell-health-overview" data-testid="cell-health-summary">
      <span>정상 {counts.normal}칸 · 오류 {counts.error}칸 · 대기 {counts.unavailable}칸</span>
      <button type="button" className="tb-btn" aria-pressed={showErrors}
        onClick={() => { setShowErrors((value) => !value); setPage(1); }}>오류 셀</button>
    </div>
    {showErrors ? (
      <section className="table-tab health-tab" data-testid="tab-health" aria-label="오류 셀">
        {errors.length ? <ul className="cell-health-errors">
          {errors.slice(page.rangeStart - 1, page.rangeEnd).map(({ id, presentation }) => (
            <li key={id}>
              <button type="button" className="tb-btn" onClick={() => onOpenEvidence(id)}>
                {id} {CELL_BY_ID.get(id)?.titleKo}
              </button>
              <span><strong>{cellPresentationLabel(presentation)}</strong> · {presentation.detailKo}</span>
            </li>
          ))}
        </ul> : <p className="empty-hint">오류 셀 0칸</p>}
        <CompactPager {...page} label="오류 셀 페이지" onPage={setPage} />
      </section>
    ) : <ConnectorHealthTab {...connectorProps} />}
  </div>;
}
