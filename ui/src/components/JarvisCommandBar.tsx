import type { KeyboardEvent } from "react";
import type { HubTabId } from "../data/cells";

export type HubMode = HubTabId | "holdings";
const MODES: { id: HubMode; labelKo: string }[] = [
  { id: "cockpit", labelKo: "메인" },
  { id: "situation", labelKo: "1H 정세" },
  { id: "scorecard", labelKo: "전진 채점" },
  { id: "health", labelKo: "커넥터 헬스" },
  { id: "breaking", labelKo: "속보 데스크" },
  { id: "holdings", labelKo: "보유종목 감시" },
];

export function HubModeSwitcher({ mode, onChange }: { mode: HubMode; onChange: (mode: HubMode) => void }): JSX.Element {
  function navigate(event: KeyboardEvent<HTMLButtonElement>, index: number): void {
    let nextIndex: number;
    switch (event.key) {
      case "ArrowLeft": nextIndex = (index - 1 + MODES.length) % MODES.length; break;
      case "ArrowRight": nextIndex = (index + 1) % MODES.length; break;
      case "Home": nextIndex = 0; break;
      case "End": nextIndex = MODES.length - 1; break;
      default: return;
    }
    event.preventDefault();
    const next = MODES[nextIndex].id;
    onChange(next);
    document.getElementById(`hub-tab-${next}`)?.focus();
  }

  return <nav className="hub-tabs" aria-label="상황실 보기" role="tablist" data-testid="hub-mode-switcher" data-flow-mask="text">
    {MODES.map(({ id, labelKo }, index) => (
      <button key={id} id={`hub-tab-${id}`} data-testid={`hub-tab-${id}`} className={`hub-tab${mode === id ? " active" : ""}`}
        type="button" role="tab" aria-selected={mode === id} aria-controls={`hub-panel-${id}`}
        tabIndex={mode === id ? 0 : -1} onClick={() => onChange(id)} onKeyDown={(event) => navigate(event, index)}>{labelKo}</button>
    ))}
  </nav>;
}
