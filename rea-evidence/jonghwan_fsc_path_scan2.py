# -*- coding: utf-8 -*-
"""금융위 보도자료 경로 2차: JS 렌더링 페이지 구조 및 널리 알려진 경로 확인."""

import urllib.request, ssl, re

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()


def get(url, n=300000):
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
        return r.status, r.read(n).decode("utf-8", errors="replace"), dict(r.headers)


# 1) 금융위 메인에 포함된 script 경로에서 press 관련 찾기
st, html, hdrs = get("https://www.fsc.go.kr/")
scripts = set(re.findall(r'(?:src|href)=["\']([^"\']+)["\']', html))
press_like = [
    s
    for s in scripts
    if any(k in s.lower() for k in ("press", "pr", "bod", "news", "menu"))
]
for s in sorted(press_like)[:30]:
    print("ASSET:", s[:160])

# 메인 HTML에서 '보도자료' 텍스트 주변
idx = 0
count = 0
while count < 6:
    idx = html.find("보도자료", idx)
    if idx == -1:
        break
    print("CTX:", html[max(0, idx - 250) : idx + 120].replace("\n", " ")[-330:])
    print("----")
    idx += 4
    count += 1
