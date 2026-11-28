# Theme tokens

## Part 1 — Compact summary

| Token | Value |
| --- | --- |
| --bg-canvas | #05070B |
| --bg-panel | rgb(12 18 28 / 0.78) |
| --bg-hover | rgba(255, 255, 255, 0.06) |
| --text-primary | #FFFFFF |
| --text-secondary | #B8C2D0 |
| --text-muted | #7D8796 |
| --line | rgba(255, 255, 255, 0.16) |
| --signal-green | #00E676 |
| --signal-red | #FF5252 |
| --focus-blue | #2979FF |
| --radius-window | 14px |
| --radius-cell | 6px |
| --font-ko | Pretendard, Noto Sans KR, Malgun Gothic, system-ui |

Type: 11–15px UI, 18px stock name, 15px center verdict. No serif. No extra hues.

Blur: `backdrop-filter: blur(14px)` on `.window-frame` only. Panels are translucent so the blur reads as frost. Cells stay opaque green or red. One canvas draws the arcs.

Motion: arc travel from a cell, through the gutter conduit, into the center aperture and orb. Green is bullish. Red is bearish. The hub border follows the same tilt.

Breakpoints: rail shrinks under 1199px. Hub rows grow at min-height 1366px and min-width 1800px. Shipping frame is about 1480×920.

## Part 2 — Source

Full sheet: `ui/src/styles/glass.css`. Tokens and the glass frame:

```css
:root {
  --bg-canvas: #05070B;
  --bg-panel: rgb(12 18 28 / 0.78);
  --bg-hover: rgba(255, 255, 255, 0.06);
  --text-primary: #FFFFFF;
  --text-secondary: #B8C2D0;
  --text-muted: #7D8796;
  --line: rgba(255, 255, 255, 0.16);
  --signal-green: #00E676;
  --signal-red: #FF5252;
  --focus-blue: #2979FF;
  --radius-window: 14px;
  --radius-cell: 6px;
  --font-ko: "Pretendard", "Noto Sans KR", "Malgun Gothic", system-ui, sans-serif;
}

.window-frame {
  z-index: 2;
  border-radius: var(--radius-window);
  background-color: var(--bg-panel);
  border: 1px solid var(--line);
  box-shadow: inset 0 1px 0 rgb(255 255 255 / 0.16);
  backdrop-filter: blur(14px);
}

.center-hub {
  border-radius: var(--radius-window);
  background: transparent;
  border: 1px solid var(--line);
  overflow: clip;
}
.center-hub::before {
  z-index: 0;
  background: var(--bg-panel);
  box-shadow: inset 0 1px 0 rgb(255 255 255 / 0.22);
}
.center-hub:has([data-flow-tilt="bull"]) { border-color: rgb(0 230 118 / 0.72); }
.center-hub:has([data-flow-tilt="bear"]) { border-color: rgb(255 82 82 / 0.72); }

.flow-canvas { position: absolute; z-index: 1; }
```
