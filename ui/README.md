# 아부지 Phase 1 — 방사형 조종석 UI (`ui/`)

Tauri v2 Frosted Glassmorphism 프론트엔드. 10×10 = 100개 히트맵 셀 + 중앙 `[사용자]` 허브 3탭(추천&감시 / 전진 채점 / 커넥터 헬스) + 단일 `<canvas>` Bezier 흐름선 오버레이.

## 실행

```sh
cd ui
npm install
npm run dev      # http://localhost:5173 (백엔드 미연결 시 읽기 전용 오프라인 데모)
npm test         # Vitest 유닛테스트
npm run build    # tsc + vite production build
```

## 데이터 소스

- **Tauri**: `window.__TAURI_INTERNALS__` 감지 시 `@tauri-apps/api/core` `invoke` + `listen("cockpit:tick")`
- **REST/WS 폴백**: `http://127.0.0.1:8787` + `ws://127.0.0.1:8787/ws`
- **둘 다 없으면**: 내장 데모 시나리오로 읽기 전용 동작(오프라인 배지 표시)

## 불변식 (검사는 `src/test/`)

- `backdrop-filter: blur`는 `.window-frame` 10개 + `.center-hub` 1개 = **정확히 11개 프레임**에만 적용. `.heatmap-cell` 등 나머지 요소에는 금지(60fps 유지, 설계서 §5.6-5).
- **Zero Order Surface**: 매수/매도 주문 버튼·모달·수량 입력 일절 없음. 추천 종목은 "참고 가이드 (실제 주문은 토스 앱/WTS에서 직접 수행)" 라벨과 함께 참고 가격만 표시.
