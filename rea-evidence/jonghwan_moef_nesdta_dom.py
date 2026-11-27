# -*- coding: utf-8 -*-
"""기재부 nesdta.do HTML 구조 분석 - 목록 DOM 파악."""

import urllib.request, ssl, re

UA = {
    "User-Agent": "Mozilla/5.0 (Windows NT 10.0; Win64; X64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/158.0.0.0 Safari/537.36"
}
CTX = ssl.create_default_context()

req = urllib.request.Request(
    "https://www.moef.go.kr/nw/nes/nesdta.do?bbsId=MOSFBBS_000000000028&menuNo=4010100",
    headers=UA,
)
with urllib.request.urlopen(req, timeout=25, context=CTX) as r:
    html = r.read(800000).decode("utf-8", errors="replace")

# 모든 a 태그 href 유니크 패턴
hrefs = re.findall(r'<a[^>]+href=["\']([^"\']+)["\']', html)
uniq = {}
for h in hrefs:
    key = re.sub(r"jsessionid=[^?&;]*", "", h)[:100]
    uniq[key] = uniq.get(key, 0) + 1
for k, v in sorted(uniq.items(), key=lambda x: -x[1])[:25]:
    print(f"{v:3d}  {k}")

# 날짜/게시글 흔적: MOSF_ 패턴
mosf = sorted(set(re.findall(r"MOSF_\d+", html)))
print("MOSF ids:", len(mosf), mosf[:5])

# 목록 마크업 조각 출력
idx = html.find("목록")
i2 = html.find("2026")
print(
    "--- around first date:",
    html[i2 - 400 : i2 + 200].replace("\n", " ")[:600] if i2 > -1 else "no date",
)
