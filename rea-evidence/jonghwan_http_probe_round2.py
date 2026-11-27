# -*- coding: utf-8 -*-
"""
2차 정밀 프로브: 금융위/기재부 실제 보도자료 경로, DART 에러 응답, data.go.kr 후보.
"""

import json, time, urllib.request, urllib.error, ssl

UA = (
    "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 "
    "(KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
)
CTX = ssl.create_default_context()


def http_probe(name, url, method="GET", data=None, headers=None, timeout=20):
    h = {"User-Agent": UA, "Accept": "*/*"}
    if headers:
        h.update(headers)
    t0 = time.perf_counter()
    status, body, err = None, b"", None
    req = urllib.request.Request(url, data=data, headers=h, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout, context=CTX) as r:
            status = r.status
            body = r.read(30000)
    except urllib.error.HTTPError as e:
        status = e.code
        body = e.read(30000)
    except Exception as e:
        err = repr(e)
    ms = int((time.perf_counter() - t0) * 1000)
    try:
        text = body.decode("utf-8", errors="replace")
    except Exception:
        text = repr(body)
    return {
        "name": name,
        "url": url[:200],
        "status": status,
        "ms": ms,
        "bytes": len(body),
        "err": err,
        "head": text[:600],
    }


RESULTS = []

# 금융위 실제 보도자료 경로 후보 (리디자인 후)
RESULTS.append(http_probe("fsc_press_candidate_1", "https://www.fsc.go.kr/pr/list"))
RESULTS.append(http_probe("fsc_press_candidate_2", "https://www.fsc.go.kr/press"))
RESULTS.append(http_probe("fsc_main", "https://www.fsc.go.kr/"))

# 기재부 보도자료/보도설명자료
RESULTS.append(http_probe("moef_press_list", "https://www.moef.go.kr/lw/press/list.do"))
RESULTS.append(
    http_probe("moef_press_list2", "https://www.moef.go.kr/lw/synap/list.do?menuId=201")
)

# DART no-key 에러 응답 구조 (endpoint liveness 증명)
RESULTS.append(
    http_probe(
        "dart_list_nokev",
        "https://opendart.fss.or.kr/api/list.json?corp_code=00126380&bgn_de=20261101&end_de=20261127",
    )
)
RESULTS.append(
    http_probe(
        "dart_fnltt_nokev",
        "https://opendart.fss.or.kr/api/fnlttSinglAcntAll.json?corp_code=00126380&bsns_year=2025&reprt_code=11011",
    )
)

# data.go.kr 금융위 주식시세 후보 (no key -> error code로 liveness 증명)
for sid in (
    "StockPriceInformationSvc",
    "GetStockSecuritiesInfoService",
    "FscStockPriceService",
):
    RESULTS.append(
        http_probe(
            f"odcloud_{sid}",
            f"https://api.odcloud.kr/api/{sid}/v1/getStockPriceInfo?page=1&perPage=1",
        )
    )

# 네이버 뉴스 API liveness (no key -> 401 error json = endpoint live)
RESULTS.append(
    http_probe(
        "naver_news_nokev",
        "https://openapi.naver.com/v1/search/news.json?query=%EC%A3%BC%EC%8B%9D&display=5",
    )
)

with open(
    "rea-evidence/jonghwan_http_probe_results_r2.json", "w", encoding="utf-8"
) as f:
    json.dump(RESULTS, f, ensure_ascii=False, indent=2)

for r in RESULTS:
    print(
        f"{r['name']}: status={r['status']} ms={r['ms']} bytes={r['bytes']} err={r['err']}"
    )
