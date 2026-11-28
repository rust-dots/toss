# Layout

Single desktop screen. No router. Entry is `ui/src/App.tsx`. The shell is a CSS grid, not a shared layout component.

Render branch (desktop, the only shipping layout):

1. Top bar `.top-bar` — Korean purpose line, KST clock, phase, DART freshness, integrity badge, market mode, quality score, autopilot pill.
2. Empty gutters `[data-flow-gutter="left|right"]` where the canvas draws conduits.
3. `<FlowCanvas>` absolutely over the grid, under the frames.
4. Ten `<RadialWindow>` frames, grid areas C01–C10. Left rail top to bottom: C01, C10, C09, C08, C07. Right rail top to bottom: C02, C03, C04, C05, C06.
5. Center `.center-hub` spanning all five rows. Seven stacked rows: account, telemetry plus money flow, signal convergence (world-flow verdict), breaking news, picks plus manual order, holdings.

```tsx
return (
  <div className="radial-root" data-testid="radial-root">
    <header className="top-bar" data-testid="top-bar">
      <h1 className="top-purpose">글로벌·공시 → 매수·방어 상황실</h1>
    </header>
    <div data-flow-gutter="left" aria-hidden="true" />
    <div data-flow-gutter="right" aria-hidden="true" />
    <FlowCanvas arcs={arcs} eligibleCellIds={eligibleCellIds} trace={trace} />
    {/* ten RadialWindow frames */}
    <section className="center-hub" data-testid="center-hub">
      {/* account, telemetry, SignalConvergenceCore, breaking, DecisionDesk, holdings */}
    </section>
  </div>
);
```

Grid from `ui/src/styles/glass.css`:

```css
.radial-root {
  display: grid;
  grid-template-columns: var(--rail-width) var(--conduit-w) minmax(0, 1fr) var(--conduit-w) var(--rail-width);
  grid-template-rows: repeat(5, minmax(0, 1fr));
  grid-template-areas:
    "C01 gutterL hub gutterR C02"
    "C10 gutterL hub gutterR C03"
    "C09 gutterL hub gutterR C04"
    "C08 gutterL hub gutterR C05"
    "C07 gutterL hub gutterR C06";
  padding: 46px 12px 12px;
  overflow: hidden;
}
```
