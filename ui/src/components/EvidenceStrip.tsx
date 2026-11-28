import type { ComponentProps } from "react";
import type { CellPresentation } from "../api/types";
import { EvidenceStrip as HeadlineEvidenceStrip } from "./HubTabs";
import { cellPresentationLabel } from "./RadialWindow";

export function EvidenceStrip({ presentation, ...props }: ComponentProps<typeof HeadlineEvidenceStrip> & {
  presentation?: CellPresentation;
}): JSX.Element {
  return <>
    <HeadlineEvidenceStrip {...props} />
    {presentation && "detailKo" in presentation && (
      <p className="cell-evidence-status" data-testid="cell-evidence-status" data-cell-state={presentation.kind}>
        <strong>{cellPresentationLabel(presentation)}</strong> · {presentation.detailKo}
      </p>
    )}
  </>;
}
