# -*- coding: utf-8 -*-
"""금융위/기재부 보도자료 실제 경로 탐색."""

import urllib.request, ssl, re

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()


def get(url, n=250000):
    req = urllib.request.Request(url, headers=UA)
    with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
        return r.status, r.read(n).decode("utf-8", errors="replace")


st, html = get("https://www.fsc.go.kr/")
print("fsc main status:", st)
links = set(
    re.findall(r'href=["\']([^"\']*(?:press|/pr/|bod|news)[^"\']*)["\']', html, re.I)
)
for l in sorted(links)[:50]:
    print("LINK:", l[:150])

st2, html2 = get("https://www.moef.go.kr/")
print("moef main status:", st2)
links2 = set(
    re.findall(
        r'href=["\']([^"\']*(?:press|synap|lw/|bod|news)[^"\']*)["\']', html2, re.I
    )
)
for l in sorted(links2)[:50]:
    print("MOEF LINK:", l[:150])
