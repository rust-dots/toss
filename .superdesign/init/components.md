# Shared UI primitives

Framework: React 18 + Vite. No component library (no Tailwind, shadcn, Radix, MUI). Styling is vanilla CSS in `ui/src/styles/glass.css`.

There is no shared Button/Input/Card primitive directory. Controls are native `<button>`, `<input>`, and `<select>` styled by cockpit classes.

The only cross-screen visual primitive is the flow canvas.

## FlowCanvas
- Path: `ui/src/components/FlowCanvas.tsx`
- Description: One full-viewport canvas that draws green and red arcs from the ten windows into the center orb. It never covers text (`data-flow-mask="text"`).
- Props: `arcs`, `eligibleCellIds`, `trace`, `paused`

```tsx
return <canvas ref={canvasRef} className="flow-canvas" aria-hidden="true" data-testid="flow-canvas" />;
```
