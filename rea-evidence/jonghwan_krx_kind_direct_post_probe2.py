# -*- coding: utf-8 -*-
"""
C09 KRX KIND 직접 POST 실증 프로브 2차: 응답 charset(euc-kr) 확인 및 실데이터 검증.
"""

import json, time, urllib.request, urllib.error, ssl, re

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
    "User-Agent": (
        "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 "
        "(KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
    ),
    "Accept": "application/json, text/javascript, */*; q=0.01",
}


def probe(body, referer):
    headers = dict(HDRS)
    headers["Referer"] = referer
    t0 = time.perf_counter()
    req = urllib.request.Request(
        URL, data=body.encode("utf-8"), headers=headers, method="POST"
    )
    status, raw = None, b""
    try:
        with urllib.request.urlopen(req, timeout=20) as r:
            status = r.status
            raw = r.read(60000)
    except urllib.error.HTTPError as e:
        status = e.code
        raw = e.read(60000)
    dt = int((time.perf_counter() - t0) * 1000)
    return status, raw, dt


status, raw, ms = probe(
    BODY_91,
    "https://kind.krx.co.kr/disclosure/todaydisclosure.do?method=searchTodayDisclosureMain",
)
text = raw.decode("euc-kr", errors="replace")

rows = re.findall(r"<tr[^>]*>(.*?)</tr>", text, re.S)
data_rows = [r for r in rows if "onclick" in r or "/disclosure/" in r]
sample = None
if data_rows:
    # 첫 데이터 행에서 시간/회사/제목 추출
    m = re.search(r"(\d{2}:\d{2})", text)
    t = m.group(1) if m else None
    link = re.search(r"todaydisclosureview\.do[^'\"\s]*", text)
    sample = {
        "first_time": t,
        "first_link_href": link.group(0)[:200] if link else None,
        "tr_count": len(rows),
        "data_tr_count": len(data_rows),
    }

out = {
    "url": URL,
    "status": status,
    "ms": ms,
    "bytes": len(raw),
    "row_counts": {"tr_total": len(rows), "tr_with_link": len(data_rows)},
    "sample": sample,
    "text_sample_head": text[:800],
}
with open(
    "rea-evidence/jonghwan_krx_kind_post_probe_result2.json", "w", encoding="utf-8"
) as f:
    json.dump(out, f, ensure_ascii=False, indent=2)
print(
    json.dumps(
        {k: out[k] for k in ("status", "ms", "bytes", "row_counts", "sample")},
        ensure_ascii=False,
        indent=1,
    )
)
print("HEAD:", text[:500])
