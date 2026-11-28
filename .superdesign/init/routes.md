# Routes

No client router. The Tauri window and the static `ui/dist` index both mount one React tree.

| Path | File | Layout |
| --- | --- | --- |
| `/` | `ui/src/App.tsx` | Radial cockpit shell |

The screen is the trading situation room. Outer windows are visualization. The center hub is the decision: Korean flow sentence, named stock, Toss order book, confirmed buy or sell.
