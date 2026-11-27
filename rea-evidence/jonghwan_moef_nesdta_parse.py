# -*- coding: utf-8 -*-
"""기재부 nesdta.do 보도자료 목록 파싱 - 실제 게시글 제목/링크 추출."""

import urllib.request, ssl, re, json, time

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()

req = urllib.request.Request(
    "https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028&menuNo=4010100",
    headers=UA,
)
t0 = time.perf_counter()
with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
    html = r.read(600000).decode("utf-8", errors="replace")
    status = r.status
ms = int((time.perf_counter() - t0) * 1000)

# 게시판 목록 구조 찾기: tr/td 내 링크
trs = re.findall(r"<tr[^>]*>(.*?)</tr>", html, re.S)
data_rows = []
for tr in trs:
    m = re.search(
        r'<a[^>]+href=["\']([^"\']*(?:detailNttView|nesdta|NttId)[^"\']*)["\'][^>]*>(.*?)</a>',
        tr,
        re.S,
    )
    if m:
        href, inner = m.group(1), re.sub(r"<[^>]+>", "", m.group(2)).strip()
        if len(inner) >= 8:
            data_rows.append({"title": inner[:100], "href": href[:170]})
print("status:", status, "ms:", ms, "data_rows:", len(data_rows))
for d in data_rows[:10]:
    print(" ", d["title"][:70])
    print("     ->", d["href"][:130])

with open("rea-evidence/jonghwan_moef_nesdta_result.json", "w", encoding="utf-8") as f:
    json.dump(
        {
            "url": "https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028&menuNo=4010100",
            "status": status,
            "ms": ms,
            "data_rows": len(data_rows),
            "sample": data_rows[:5],
        },
        f,
        ensure_ascii=False,
        indent=2,
    )
