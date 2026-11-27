/// <reference types="vitest/globals" />
import "@testing-library/jest-dom/vitest";

// jsdom에 matchMedia 등 없는 API 최소 폴리필
if (typeof window !== "undefined") {
  if (!window.matchMedia) {
    window.matchMedia = ((query: string) =>
      ({
        matches: false,
        media: query,
        onchange: null,
        addListener: () => undefined,
        removeListener: () => undefined,
        addEventListener: () => undefined,
        removeEventListener: () => undefined,
        dispatchEvent: () => false,
      }) as MediaQueryList) as never;
  }
}
