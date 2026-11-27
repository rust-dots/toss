# -*- coding: utf-8 -*-
"""기재부(moef.go.kr) 보도자료 목록 경로 탐색 - 보도설명자료/보도자료 게시판."""

import urllib.request, ssl, re, json, time

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()


def get(url, n=500000):
    req = urllib.request.Request(url, headers=UA)
    t0 = time.perf_counter()
    try:
        with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
            body = r.read(n)
            status = r.status
    except urllib.error.HTTPError as e:
        return (
            e.code,
            int((time.perf_counter() - t0) * 1000),
            e.read(n).decode("utf-8", errors="replace"),
        )
    ms = int((time.perf_counter() - t0) * 1000)
    return status, ms, body.decode("utf-8", errors="replace")


candidates = [
    (
        "moef_press_bbs",
        "https://www.moef.go.kr/nw/mosfnw/pressList.do?bbsId=MOSFBBS_000000001&menuNo=4040200",
    ),
    ("moef_pr_lw", "https://www.moef.go.kr/lw/pressList.do"),
    (
        "moef_nw_list",
        "https://www.moef.go.kr/nw/mosfnw/newsList.do?bbsId=MOSFBBS_000000001&menuNo=4040100",
    ),
    (
        "moef_press_4020300",
        "https://www.moef.go.kr/nw/mosfnw/synapView.do?menuNo=4020300",
    ),
]
for name, url in candidates:
    st, ms, html = get(url)
    title = re.search(r"<title>(.*?)</title>", html, re.S)
    is_err = "<title>Error</title>" in html[:2000] or "<title>Error" in html[:3000]
    print(
        f"{name}: {st} {ms}ms err_page={is_err} title={(title.group(1).strip()[:60] if title else '-')} bytes={len(html)}"
    )
