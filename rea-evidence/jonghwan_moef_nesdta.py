# -*- coding: utf-8 -*-
"""기재부 보도자료: /nw/nes/nesdta.do (뉴스/보도자료 게시판) 직접 확인."""

import urllib.request, ssl, re, json, time

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()


def get(url, n=600000):
    req = urllib.request.Request(url, headers=UA)
    t0 = time.perf_counter()
    with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
        body = r.read(n)
        status = r.status
    ms = int((time.perf_counter() - t0) * 1000)
    return status, ms, body.decode("utf-8", errors="replace")


url = (
    "https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028&menuNo=4010100"
)
st, ms, html = get(url)
is_err = "<title>Error" in html[:3000]
title = re.search(r"<title>(.*?)</title>", html, re.S)
print(
    f"nesdta: {st} {ms}ms err={is_err} title={(title.group(1).strip()[:60] if title else '-')} bytes={len(html)}"
)

if not is_err:
    rows = re.findall(
        r'<a[^>]+href=["\']([^"\']*(?:nesdta|detailNtt)[^"\']*)["\'][^>]*>([^<]{8,})</a>',
        html,
    )
    print("rows:", len(rows))
    for h, t in rows[:8]:
        print(" ", t.strip()[:64], "->", h[:110])
    with open(
        "rea-evidence/jonghwan_moef_nesdta_result.json", "w", encoding="utf-8"
    ) as f:
        json.dump(
            {
                "url": url,
                "status": st,
                "ms": ms,
                "rows": len(rows),
                "sample": [
                    {"title": t.strip()[:80], "href": h[:160]} for h, t in rows[:5]
                ],
            },
            f,
            ensure_ascii=False,
            indent=2,
        )
