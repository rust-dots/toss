# -*- coding: utf-8 -*-
"""
C07~C09 실측 프로브 (종환 워커) - 일괄 HTTP GET/POST 실측.
로그인·페이월·봇차단 우회 없음. 공개 엔드포인트만 1회씩 호출.
"""

import json, time, urllib.request, urllib.error, ssl, socket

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
            body = r.read(40000)
    except urllib.error.HTTPError as e:
        status = e.code
        body = e.read(40000)
    except Exception as e:
        err = repr(e)
    ms = int((time.perf_counter() - t0) * 1000)
    ct = ""
    try:
        ct = r.headers.get("Content-Type", "") if err is None else ""
    except Exception:
        pass
    res = {
        "name": name,
        "method": method,
        "url": url[:160],
        "status": status,
        "ms": ms,
        "bytes": len(body),
        "content_type": ct,
        "err": err,
    }
    # Parse sample
    sample = None
    if body:
        try:
            text = body.decode("utf-8", errors="replace")
        except Exception:
            text = repr(body)
        if "json" in ct or text[:1] in ("{", "["):
            try:
                j = json.loads(text)
                if isinstance(j, dict):
                    sample = {"json_keys": list(j.keys())[:20]}
                    for k in list(j.keys())[:5]:
                        v = json.dumps(j[k], ensure_ascii=False)
                        sample["sample." + k] = v[:300]
                elif isinstance(j, list):
                    sample = {
                        "list_len": len(j),
                        "first": json.dumps(j[0], ensure_ascii=False)[:300]
                        if j
                        else None,
                    }
            except Exception:
                pass
        if sample is None:
            sample = {"head": text[:400]}
    res["sample"] = sample
    return res


RESULTS = []

# ---------- C07 ----------
RESULTS.append(
    http_probe("c07_openfda_drugsfda", "https://api.fda.gov/drug/drugsfda.json?limit=5")
)
RESULTS.append(
    http_probe("c07_openfda_510k", "https://api.fda.gov/device/510k.json?limit=5")
)
RESULTS.append(
    http_probe(
        "c07_clinicaltrials_v2", "https://clinicaltrials.gov/api/v2/studies?pageSize=5"
    )
)

# ---------- C09 RSS ----------
RESULTS.append(
    http_probe("c09_einfomax_rss", "https://news.einfomax.co.kr/rss/allArticle.xml")
)
RESULTS.append(http_probe("c09_hankyung_rss", "https://www.hankyung.com/feed/all-news"))
RESULTS.append(http_probe("c09_mk_rss", "https://www.mk.co.kr/rss/30000001/"))
RESULTS.append(http_probe("c09_edaily_rss", "http://rss.edaily.co.kr/edaily_news.xml"))

# ---------- C08/C09 policy press ----------
RESULTS.append(
    http_probe("c08_fsc_press", "https://www.fsc.go.kr/press/list?menuCode=10")
)
RESULTS.append(
    http_probe("c08_moef_press", "https://www.moef.go.kr/lw/synap/synapView.do")
)
RESULTS.append(http_probe("c08_fsc_rss", "https://www.fsc.go.kr/rss/press"))
RESULTS.append(
    http_probe(
        "c08_data_go_kr_fsc_stock_price_endpoint_ping",
        "https://api.odcloud.kr/api/ApplyserviceStatuses/getApplyserviceStatues?page=1&perPage=1",
    )
)

# ---------- C09 DART list (no key -> expect error json proving endpoint live) ----------
RESULTS.append(
    http_probe(
        "c09_opendart_list_nokeY_ping",
        "https://opendart.fss.or.kr/api/list.json?corp_code=00000000&bgn_de=20261127&end_de=20261127",
    )
)

with open("rea-evidence/jonghwan_http_probe_results.json", "w", encoding="utf-8") as f:
    json.dump(RESULTS, f, ensure_ascii=False, indent=2)

for r in RESULTS:
    line = f"{r['name']}: status={r['status']} ms={r['ms']} bytes={r['bytes']} err={r['err']}"
    print(line)
