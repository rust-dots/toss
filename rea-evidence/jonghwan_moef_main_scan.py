# -*- coding: utf-8 -*-
"""기재부 메인에서 실제 보도자료 메뉴 링크 추출 (보도자료 텍스트 기준)."""

import urllib.request, ssl, re

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()

req = urllib.request.Request("https://www.moef.go.kr/", headers=UA)
with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
    html = r.read(600000).decode("utf-8", errors="replace")

# 보도자료 / 보도설명자료 / 언론 텍스트 근처 링크
for kw in ("보도자료", "보도설명", "언론", "press"):
    idx = 0
    n = 0
    while n < 4:
        idx = html.find(kw, idx)
        if idx == -1:
            break
        ctx = html[max(0, idx - 400) : idx + 150]
        m = re.findall(r'href=["\']([^"\']+)["\']', ctx)
        print(f"[{kw}] links near:", m[-3:] if m else "none")
        idx += len(kw)
        n += 1
    print("----")
