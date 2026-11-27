# -*- coding: utf-8 -*-
"""금융위 /no010101 보도자료 목록 페이지 상태 확인."""

import urllib.request, ssl, re, json, time

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()


def get(url, n=300000):
    req = urllib.request.Request(url, headers=UA)
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
        body = r.read(n)
        status = r.status
    ms = int((time.perf_counter() - t0) * 1000)
    return status, ms, body.decode("utf-8", errors="replace")


st, ms, html = get("https://www.fsc.go.kr/no010101")
print("status:", st, "ms:", ms, "bytes:", len(html))

# 목록 항목 존재 여부
items = re.findall(r'<a[^>]+href=["\']([^"\']*)["\'][^>]*>([^<]{6,})</a>', html)
cand = [(h, t.strip()) for h, t in items if any(c.isdigit() for c in h) or "no0" in h]
print("candidate links:", len(cand))
for h, t in cand[:15]:
    print(" ", t[:60], "->", h[:100])

# XHR 단서: JS 파일 참조
js = set(re.findall(r'src=["\']([^"\']+\.js[^"\']*)["\']', html))
for j in sorted(js)[:20]:
    print("JS:", j[:150])

print("TITLE:", re.search(r"<title>(.*?)</title>", html, re.S).group(1).strip()[:80])
