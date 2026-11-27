# -*- coding: utf-8 -*-
"""기재부 nesdta.do: MOSF_ 게시글 ID 주변 DOM 분석 - 실제 목록 링크 구조 파악."""

import urllib.request, ssl, re, json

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

items = []
for m in re.finditer(r"MOSF_\d+", html):
    sid = m.group(0)
    start = max(0, m.start() - 500)
    ctx = html[start : m.end() + 500]
    # anchor around
    am = re.findall(r'<a[^>]+href=["\']([^"\']+)["\'][^>]*>(.{0,200}?)</a>', ctx, re.S)
    texts = [re.sub(r"<[^>]+>", "", t).strip()[:70] for _, t in am]
    if any(texts):
        items.append({"id": sid, "anchors": texts[:3]})

print("items with anchors:", len(items))
seen = set()
for it in items[:12]:
    key = it["id"]
    if key in seen:
        continue
    seen.add(key)
    print(it["id"], "->", it["anchors"])

# 첫 게시글 컨텍스트 저장
first = html.find("MOSF_000000000080029")
with open("rea-evidence/jonghwan_moef_nesdta_result.json", "w", encoding="utf-8") as f:
    json.dump(
        {"status": 200, "mosf_ids_found": len(seen), "sample": items[:8]},
        f,
        ensure_ascii=False,
        indent=2,
    )
