# Radial Intelligence Cockpit

## Product

Korean desktop situation room for a human who confirms a Toss order. Outer ten windows show whether each part of the economy is green or red. The center says which stock that flow names, and why, in one sentence. Clicking the name opens the order book. Nothing submits until the person checks the confirmation.

## Layout

1480×920 zero-scroll grid. Left rail C01 C10 C09 C08 C07. Right rail C02 C03 C04 C05 C06. Twenty-pixel gutters between rails and the hub are the conduit lanes. Center hub is seven rows: account, telemetry, world-flow verdict plus orb, news, picks and order, holdings.

## Color and type

Use only these. Do not add serif fonts, purple, pink, amber, or extra neon.

- Canvas #05070B
- Panel rgb(12 18 28 / 0.78) with 14px blur on the ten frames and a 1px white top highlight
- Text #FFFFFF, secondary #B8C2D0, muted #7D8796
- Line rgba(255,255,255,0.16)
- Green #00E676 bullish, red #FF5252 bearish, blue #2979FF focus only
- Font: Pretendard, Noto Sans KR, Malgun Gothic, system-ui
- Window radius 14px, cell radius 6px

## Motion

One canvas. Arcs leave a cell, run the gutter, and enter the center aperture. Green arcs when the cell is bullish, red when bearish. The hub rim matches the net tilt. Text never sits under a bright arc.

## Copy

Korean. The center sentence is the largest type. Example shape: "녹색이 더 많습니다. 이 방향은 경기가 받칩니다." Do not invent prices. If the book is unavailable, say the Toss quote connection is required.
