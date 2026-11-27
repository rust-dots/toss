# -*- coding: utf-8 -*-
"""route_schema.json 준수 검증기 - jsonschema 없이 수동 검증."""

import json, re, glob, os

SCHEMA = json.load(open("connectors/route_schema.json", encoding="utf-8"))
REQUIRED = SCHEMA["required"]
ENUMS = {
    "protocol": SCHEMA["properties"]["protocol"]["enum"],
    "route_tier": SCHEMA["properties"]["route_tier"]["enum"],
    "feasibility": SCHEMA["properties"]["feasibility"]["enum"],
    "method": SCHEMA["properties"]["method"]["enum"],
}
CELL_PAT = re.compile(r"^C(0[1-9]|10)-(0[1-9]|10)$")
CAT_PAT = re.compile(r"^C(0[1-9]|10)$")

ALLOWED_FILES = {
    "c07_openfda",
    "c07_clinicaltrials_v2",
    "c08_fsc_stock_price",
    "c08_opendart_financials",
    "c08_kr_policy_press",
    "c09_opendart_list",
    "c09_krx_kind_today",
    "c09_naver_news_api",
    "c09_einfomax_rss",
    "c09_hankyung_rss",
    "c09_mk_rss",
    "c09_edaily_rss",
}

errors, ok = [], []
for path in sorted(glob.glob("connectors/*.spec.json")):
    name = os.path.basename(path).replace(".spec.json", "")
    try:
        d = json.load(open(path, encoding="utf-8"))
    except Exception as e:
        errors.append(f"{name}: JSON parse fail {e}")
        continue
    if name not in ALLOWED_FILES:
        errors.append(f"{name}: NOT in my exclusive file list!")
        continue
    # required
    for k in REQUIRED:
        if k not in d:
            errors.append(f"{name}: missing required '{k}'")
    # enums
    for k, allowed in ENUMS.items():
        if k in d and d[k] not in allowed:
            errors.append(f"{name}: {k}='{d[k]}' not in {allowed}")
    # category pattern
    if "category" in d and not CAT_PAT.match(d["category"]):
        errors.append(f"{name}: bad category {d['category']}")
    # default_cells pattern
    for c in d.get("default_cells", []):
        if not CELL_PAT.match(c):
            errors.append(f"{name}: bad cell {c}")
    if not d.get("default_cells"):
        errors.append(f"{name}: default_cells empty (minItems 1)")
    # types
    for k in ("poll_sec", "trust_weight", "token_bucket_per_min"):
        if k in d and not isinstance(d[k], (int, float)):
            errors.append(f"{name}: {k} not number")
    if "trust_weight" in d and not (0 <= d["trust_weight"] <= 1):
        errors.append(f"{name}: trust_weight out of range")
    if "auth_env" in d and not isinstance(d["auth_env"], list):
        errors.append(f"{name}: auth_env not list")
    if "extractors" in d and not isinstance(d["extractors"], dict):
        errors.append(f"{name}: extractors not object")
    # category prefix must match file prefix
    if "category" in d and not name.startswith(
        d["category"].lower().replace("c0", "c0")
    ):
        if not name.lower().startswith(d["category"].lower()):
            errors.append(f"{name}: site_id prefix != category {d['category']}")
    ok.append(name)

# ensure no foreign files were created
for path in sorted(glob.glob("connectors/*.spec.json")):
    name = os.path.basename(path).replace(".spec.json", "")
    if name not in ALLOWED_FILES:
        errors.append(f"FOREIGN SPEC FILE PRESENT: {name}")

print("VALIDATED:", len(ok), "->", ok)
if errors:
    print("\nERRORS:")
    for e in errors:
        print(" -", e)
    raise SystemExit(1)
print("ALL SCHEMA CHECKS PASSED")
