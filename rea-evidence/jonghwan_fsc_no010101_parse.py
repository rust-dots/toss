# -*- coding: utf-8 -*-
"""금융위 /no010101 보도자료 목록 상세 파싱."""

import urllib.request, ssl, re, json, time

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()


def get(url, n=500000):
    req = urllib.request.Request(url, headers=UA)
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
        body = r.read(n)
        status = r.status
    ms = int((time.perf_counter() - t0) * 1000)
    return status, ms, body.decode("utf-8", errors="replace")


st, ms, html = get("https://www.fsc.go.kr/no010101")

rows = re.findall(
    r'<a[^>]+href=["\']([^"\']*no010101[^"\']*)["\'][^>]*title=["\']([^"\']+)["\']',
    html,
)
sample = []
for h, t in rows[:10]:
    sample.append({"title": t[:80], "href": h[:140]})
print("press rows:", len(rows))
for s in sample[:10]:
    print(" ", s["title"][:60], "->", s["href"][:110])

det = set(re.findall(r'href=["\'](/no010101/\d+[^"\']*)["\']', html))
print("detail links:", len(det))
for d in sorted(det)[:6]:
    print("DETAIL:", d[:140])

params = sorted(
    set(re.findall(r'(?:page|pageIndex|bbsId|menuNo|searchCnd)=[^&"\'\s]+', html))
)
print("PARAMS:", params[:15])

out = {
    "url": "https://www.fsc.go.kr/no010101",
    "status": st,
    "ms": ms,
    "press_rows": len(rows),
    "detail_links": len(det),
    "sample": sample[:5],
    "params": params[:15],
}
with open("rea-evidence/jonghwan_fsc_no010101_result.json", "w", encoding="utf-8") as f:
    json.dump(out, f, ensure_ascii=False, indent=2)
