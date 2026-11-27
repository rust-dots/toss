# -*- coding: utf-8 -*-
"""
C09 KRX KIND 직접 POST 실증 프로브 (종환 워커)
REA evidence에 캡처된 request_body를 그대로 재현하여 직접 POST가 성공하는지 검증.
- 봇차단 우회 아님: 브라우저가 보낸 것과 동일한 공개 폼 파라미터를 1회 전송.
- Akamai sensor(bm-verify) 재현은 시도하지 않음(우회 금지 규칙).
"""

import base64, json, time, urllib.request, urllib.error, ssl, sys

URL = "https://kind.krx.co.kr/disclosure/todaydisclosure.do"
BODY_91 = (
    "method=searchTodayDisclosureSub&currentPageSize=15&pageIndex=1"
    "&orderMode=0&orderStat=D&marketType=&forward=todaydisclosure_sub"
    "&searchMode=&searchCodeType=&chose=S&todayFlag=Y&repIsuSrtCd="
    "&kosdaqSegment=&selDate=2026-11-27&searchCorpName=&copyUrl="
)

HDRS = {
    "Content-Type": "application/x-www-form-urlencoded; charset=UTF-8",
    "X-Requested-With": "XMLHttpRequest",
    "Referer": "https://kind.krx.co.kr/disclosure/todaydisclosure.do?method=searchTodayDisclosureMain",
    "Origin": "https://kind.krx.co.kr",
    "User-Agent": (
        "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 "
        "(KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
    ),
    "Accept": "application/json, text/javascript, */*; q=0.01",
    "Accept-Language": "ko-KR,ko;q=0.9,en;q=0.8",
}


def probe(tag, body, extra_headers=None, prewarm=False):
    headers = dict(HDRS)
    if extra_headers:
        headers.update(extra_headers)
    ctx = ssl.create_default_context()
    t0 = time.perf_counter()
    req = urllib.request.Request(
        URL, data=body.encode("utf-8"), headers=headers, method="POST"
    )
    status = None
    snippet = ""
    err = None
    try:
        if prewarm:
            preq = urllib.request.Request(
                URL + "?method=searchTodayDisclosureMain",
                headers={"User-Agent": HDRS["User-Agent"], "Accept": "text/html"},
            )
            pre = urllib.request.urlopen(preq, timeout=15, context=ctx)
            pre.read()
        with urllib.request.urlopen(req, timeout=20, context=ctx) as r:
            status = r.status
            raw = r.read(20000)
            try:
                snippet = raw.decode("utf-8", errors="replace")
            except Exception:
                snippet = repr(raw)
    except urllib.error.HTTPError as e:
        status = e.code
        try:
            snippet = e.read(20000).decode("utf-8", errors="replace")
        except Exception:
            snippet = repr(e)
    except Exception as e:
        err = repr(e)
    dt = int((time.perf_counter() - t0) * 1000)
    return {
        "tag": tag,
        "status": status,
        "ms": dt,
        "err": err,
        "snippet": snippet[:1500],
    }


results = []
# Case 1: 순수 직접 POST (사전 GET 없음)
r1 = probe("direct_post_no_context", BODY_91)
results.append(r1)
# Case 2: 메인 페이지 GET 선방문 후 POST (일반 브라우저 흐름, 우회 아님)
r2 = probe("get_then_post", BODY_91, prewarm=True)
results.append(r2)

out = {
    "probe_url": URL,
    "captured_body_sha256": "8ad7eb9cb946df2073e26dc820e4c9e5cd00d46c743fd2a4d9f1c3545365ed5a",
    "results": results,
}
with open(
    "rea-evidence/jonghwan_krx_kind_post_probe_result.json", "w", encoding="utf-8"
) as f:
    json.dump(out, f, ensure_ascii=False, indent=2)
for r in results:
    print(
        json.dumps(
            {k: r[k] for k in ("tag", "status", "ms", "err")}, ensure_ascii=False
        )
    )
    print("snippet head:", r["snippet"][:400].replace("\n", " | "))
    print("----")
