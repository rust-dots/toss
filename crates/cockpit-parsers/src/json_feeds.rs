//! JSON feed parsers: SSE SCFI, SEC EDGAR, Yahoo chart, openFDA,
//! ClinicalTrials v2, Open DART list/financials, Naver news.
//!
//! Shapes follow the real probes in `rea-evidence/seongyeong_http_probes.evidence.json`
//! and `rea-evidence/jonghwan_http_probe_results.json`, plus the extractor
//! paths in `connectors/*.spec.json`.

use serde_json::Value;

use crate::quality;
use crate::{ParseError, ParsedSignal};

/// Trims and returns a required string field.
fn need_str<'a>(v: &'a Value, path: &[&str]) -> Result<&'a str, ParseError> {
    let mut cur = v;
    for key in path {
        cur = cur
            .get(key)
            .ok_or_else(|| ParseError::Malformed(format!("missing field {}", path.join("."))))?;
    }
    cur.as_str()
        .ok_or_else(|| ParseError::Malformed(format!("field {} is not a string", path.join("."))))
}

/// clamps a float into `[-1, 1]`.
fn clamp1(v: f64) -> f64 {
    v.clamp(-1.0, 1.0)
}

// ---------------------------------------------------------------------------
// SSE SCFI
// ---------------------------------------------------------------------------

/// Parses the SSE `currentIndex?indexName=scfi` JSON.
///
/// Shape (real probe): `{data:{currentDate,lastDate,lineDataList:[{dataItemTypeName,
/// lineName_EN,currentContent,lastContent,absolute,percentage,properties:{unit_EN}}]}}`.
/// `currentContent` may be `null` (holiday/not yet published).
pub fn parse_sse_scfi(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let data = v
        .get("data")
        .ok_or_else(|| ParseError::Malformed("missing data".to_string()))?;
    let current_date = data
        .get("currentDate")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let lines = data
        .get("lineDataList")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing lineDataList".to_string()))?;
    let mut out = Vec::new();
    for line in lines {
        let type_name = line
            .get("dataItemTypeName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if type_name.is_empty() {
            continue;
        }
        let current = line.get("currentContent").and_then(Value::as_f64);
        let last = line.get("lastContent").and_then(Value::as_f64);
        let pct = line.get("percentage").and_then(Value::as_f64);
        let unit = line
            .get("properties")
            .and_then(|p| p.get("unit_EN"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let name = line
            .get("properties")
            .and_then(|p| p.get("lineName_EN"))
            .and_then(Value::as_str)
            .unwrap_or(type_name);
        let (polarity, summary) = match (current, last, pct) {
            (Some(c), Some(l), _) if c != l => {
                let p = clamp1(pct.unwrap_or_else(|| pct_change(l, c)) / 10.0);
                (
                    p,
                    format!("{name} {type_name}: {c:.4} (prev {l:.4}) {unit}"),
                )
            }
            (Some(c), _, _) => (
                0.0,
                format!("{name} {type_name}: {c:.4} (prev unavailable) {unit}"),
            ),
            _ => (0.0, format!("{name} {type_name}: not published")),
        };
        out.push(ParsedSignal {
            title: format!("SSE {type_name} {current_date}"),
            url: "https://en.sse.net.cn/currentIndex?indexName=scfi".to_string(),
            published_at: current_date.to_string(),
            ticker_hints: vec![type_name.to_string()],
            polarity_hint: polarity,
            summary,
            payload_json: serde_json::to_string(line).unwrap_or_else(|_| "{}".to_string()),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("empty lineDataList".to_string()));
    }
    Ok(out)
}

fn pct_change(old: f64, new: f64) -> f64 {
    if old.abs() > f64::EPSILON {
        (new - old) / old.abs() * 100.0
    } else {
        0.0
    }
}

// ---------------------------------------------------------------------------
// SEC EDGAR submissions
// ---------------------------------------------------------------------------

/// Parses `https://data.sec.gov/submissions/{cik}.json`.
///
/// `filings.recent` holds parallel arrays (`accessionNumber`, `filingDate`,
/// `form`, `primaryDocument`, `reportDate`).
pub fn parse_sec_edgar_submissions(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let cik = need_str(&v, &["cik"])?;
    let name = v
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("unknown issuer")
        .to_string();
    let tickers: Vec<String> = v
        .get("tickers")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let recent = v
        .get("filings")
        .and_then(|f| f.get("recent"))
        .ok_or_else(|| ParseError::Malformed("missing filings.recent".to_string()))?;
    let get_arr = |key: &str| -> Vec<String> {
        recent
            .get(key)
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|x| x.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let accessions = get_arr("accessionNumber");
    let filing_dates = get_arr("filingDate");
    let forms = get_arr("form");
    let docs = get_arr("primaryDocument");
    if accessions.is_empty() {
        return Err(ParseError::Malformed("no filings".to_string()));
    }
    let mut out = Vec::new();
    for (i, accession) in accessions.iter().take(20).enumerate() {
        let form = forms.get(i).cloned().unwrap_or_default();
        let filed = filing_dates.get(i).cloned().unwrap_or_default();
        let doc = docs.get(i).cloned().unwrap_or_default();
        let url = if doc.is_empty() {
            format!("https://www.sec.gov/Archives/edgar/data/{cik}/{accession}")
        } else {
            format!("https://www.sec.gov/Archives/edgar/data/{cik}/{accession}/{doc}")
        };
        // 8-K/current reports are the market-moving forms.
        let polarity = match form.as_str() {
            "8-K" => 0.3,
            "10-K" | "10-Q" => 0.1,
            "S-1" | "S-3" => -0.2, // new share supply
            _ => 0.0,
        };
        out.push(ParsedSignal {
            title: format!("{name} {form} filed {filed}"),
            url,
            published_at: filed.clone(),
            ticker_hints: tickers.clone(),
            polarity_hint: polarity,
            summary: format!("{name} (CIK {cik}) filed {form} (accession {accession})"),
            payload_json: serde_json::json!({
                "cik": cik,
                "name": name,
                "form": form,
                "accession": accession,
                "filing_date": filed,
                "primary_document": doc,
            })
            .to_string(),
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Yahoo chart
// ---------------------------------------------------------------------------

/// Parses the Yahoo `v8/finance/chart/{symbol}` JSON.
pub fn parse_yahoo_chart(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let meta = &v["chart"]["result"][0]["meta"];
    if meta.is_null() {
        return Err(ParseError::Malformed("missing chart.result[0].meta".into()));
    }
    let symbol = meta
        .get("symbol")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let price = meta
        .get("regularMarketPrice")
        .and_then(Value::as_f64)
        .ok_or_else(|| ParseError::Malformed("missing regularMarketPrice".to_string()))?;
    let prev = meta
        .get("chartPreviousClose")
        .and_then(Value::as_f64)
        .unwrap_or(price);
    let currency = meta.get("currency").and_then(Value::as_str).unwrap_or("");
    let change_pct = if prev.abs() > f64::EPSILON {
        (price - prev) / prev.abs() * 100.0
    } else {
        0.0
    };
    let polarity = clamp1(change_pct / 5.0);
    Ok(vec![ParsedSignal {
        title: format!("{symbol} {price:.2} {currency} ({change_pct:+.2}%)"),
        url: format!(
            "https://finance.yahoo.com/quote/{}",
            urlencoding_lite(&symbol)
        ),
        published_at: String::new(),
        ticker_hints: vec![symbol.clone()],
        polarity_hint: polarity,
        summary: format!(
            "{symbol}: {price:.2} {currency}, prev close {prev:.2}, {change_pct:+.2}%"
        ),
        payload_json: serde_json::json!({
            "symbol": symbol,
            "regularMarketPrice": price,
            "chartPreviousClose": prev,
            "change_pct": change_pct,
            "currency": currency,
        })
        .to_string(),
    }])
}

/// Minimal percent-encoding for ticker symbols (`^GSPC` -> `%5EGSPC`).
fn urlencoding_lite(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------
// openFDA
// ---------------------------------------------------------------------------

/// Parses the openFDA `drug/drugsfda.json` response.
pub fn parse_openfda_drugs(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let results = v
        .get("results")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing results".to_string()))?;
    let mut out = Vec::new();
    for r in results {
        let application_number = r
            .get("application_number")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let openfda = r.get("openfda");
        let brand = openfda
            .and_then(|o| o.get("brand_name"))
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .unwrap_or("unknown brand");
        let manufacturer = openfda
            .and_then(|o| o.get("manufacturer_name"))
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .unwrap_or("unknown manufacturer");
        // Latest submission status_date drives the published_at.
        let mut status_date = String::new();
        let mut submission_type = String::new();
        if let Some(subs) = r.get("submissions").and_then(Value::as_array) {
            let mut dates: Vec<&str> = subs
                .iter()
                .filter_map(|s| s.get("submission_status_date").and_then(Value::as_str))
                .collect();
            dates.sort_unstable();
            if let Some(latest) = dates.last() {
                status_date = iso_from_yyyymmdd(latest);
            }
            if let Some(t) = subs
                .last()
                .and_then(|s| s.get("submission_type"))
                .and_then(Value::as_str)
            {
                submission_type = t.to_string();
            }
        }
        out.push(ParsedSignal {
            title: format!("FDA {submission_type}: {brand} ({manufacturer})"),
            url: format!("https://www.accessdata.fda.gov/scripts/cder/daf/index.cfm?event=overview.process&ApplNo={}", application_number.trim_start_matches('N').trim_start_matches('0')),
            published_at: status_date,
            ticker_hints: Vec::new(),
            polarity_hint: 0.3,
            summary: format!("{brand} by {manufacturer}, appl {application_number}"),
            payload_json: serde_json::to_string(r)
                .unwrap_or_else(|_| "{}".to_string()),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("empty results".to_string()));
    }
    Ok(out)
}

/// `20261127` -> `2026-11-27` (passthrough otherwise).
fn iso_from_yyyymmdd(s: &str) -> String {
    if s.len() == 8 && s.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &s[..4], &s[4..6], &s[6..8])
    } else {
        s.to_string()
    }
}

// ---------------------------------------------------------------------------
// ClinicalTrials v2
// ---------------------------------------------------------------------------

/// Parses the ClinicalTrials.gov v2 `studies` response.
pub fn parse_clinicaltrials_v2(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let studies = v
        .get("studies")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing studies".to_string()))?;
    let mut out = Vec::new();
    for s in studies {
        let proto = &s["protocolSection"];
        let nct = proto
            .get("identificationModule")
            .and_then(|m| m.get("nctId"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if nct.is_empty() {
            continue;
        }
        let title = proto
            .get("identificationModule")
            .and_then(|m| m.get("briefTitle"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let status = proto
            .get("statusModule")
            .and_then(|m| m.get("overallStatus"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        let sponsor = proto
            .get("identificationModule")
            .and_then(|m| m.get("organization"))
            .and_then(|o| o.get("fullName"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        // Status transitions are the actionable signals.
        let polarity = match status {
            "COMPLETED" => 0.4,
            "ACTIVE" | "RECRUITING" | "ENROLLING_BY_INVITATION" => 0.2,
            "SUSPENDED" | "TERMINATED" | "WITHDRAWN" => -0.6,
            _ => 0.0,
        };
        out.push(ParsedSignal {
            title: format!("{nct} [{status}]: {title}"),
            url: format!("https://clinicaltrials.gov/study/{nct}"),
            published_at: String::new(),
            ticker_hints: Vec::new(),
            polarity_hint: polarity,
            summary: format!("{title} — sponsor {sponsor}"),
            payload_json: serde_json::to_string(s).unwrap_or_else(|_| "{}".to_string()),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("empty studies".to_string()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Crypto tickers: Upbit / Binance
// ---------------------------------------------------------------------------

/// Parses one Upbit ticker payload (`c01_upbit_ws`).
///
/// Accepts either a single object (WS frame) or an array of objects
/// (REST `https://api.upbit.com/v1/ticker?markets=KRW-BTC`). Fields per
/// the spec: `market`(code), `trade_price`, `change_rate`/
/// `signed_change_rate`, `acc_trade_volume_24h`, `timestamp`.
pub fn parse_upbit_ticker(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let rows: Vec<&Value> = match &v {
        Value::Array(items) => items.iter().collect(),
        obj @ Value::Object(_) => vec![obj],
        _ => {
            return Err(ParseError::Malformed(
                "upbit payload is not an object/array".into(),
            ))
        }
    };
    let mut out = Vec::new();
    for row in rows {
        let market = row
            .get("market")
            .or_else(|| row.get("code"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if market.is_empty() {
            continue;
        }
        let price = row
            .get("trade_price")
            .and_then(Value::as_f64)
            .ok_or_else(|| ParseError::Malformed("missing trade_price".into()))?;
        let change_rate = row
            .get("change_rate")
            .or_else(|| row.get("signed_change_rate"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let volume = row
            .get("acc_trade_volume_24h")
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let ts_ms = row.get("timestamp").and_then(Value::as_i64).unwrap_or(0);
        let published = if ts_ms > 0 {
            iso_from_epoch_ms(ts_ms)
        } else {
            String::new()
        };
        // 등락률이 곧 극성: ±2% 이상이면 포화. (`change_rate`는 0.0123 =
        // +1.23% 비율값.)
        let change_pct = change_rate * 100.0;
        let polarity = (change_rate / 0.02).clamp(-1.0, 1.0);
        let published_suffix = if published.is_empty() {
            String::new()
        } else {
            format!(", at {published}")
        };
        out.push(ParsedSignal {
            title: format!("{market} {price:.0} KRW ({change_pct:+.2}%)"),
            url: format!("https://upbit.com/exchange?code={market}"),
            published_at: published.clone(),
            ticker_hints: vec![market.to_string()],
            polarity_hint: polarity,
            summary: format!(
                "{market}: {price:.0} KRW, change {change_pct:+.2}%, volume_24h {volume:.2}{published_suffix}"
            ),
            payload_json: serde_json::json!({
                "market": market,
                "price": price,
                "change_rate": change_rate,
                "acc_trade_volume_24h": volume,
                "timestamp_ms": ts_ms,
            })
            .to_string(),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("no upbit ticker rows".into()));
    }
    Ok(out)
}

/// Parses one Binance ticker payload (`c01_binance_ws`).
///
/// Accepts the 24hr-ticker object (`s`/`c`/`P`/`v`) or the REST
/// price-only object (`symbol`/`price`).
pub fn parse_binance_ticker(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let rows: Vec<&Value> = match &v {
        Value::Array(items) => items.iter().collect(),
        obj @ Value::Object(_) => vec![obj],
        _ => {
            return Err(ParseError::Malformed(
                "binance payload is not an object/array".into(),
            ))
        }
    };
    let mut out = Vec::new();
    for row in rows {
        let symbol = row
            .get("symbol")
            .or_else(|| row.get("s"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        if symbol.is_empty() {
            continue;
        }
        let price = row
            .get("price")
            .or_else(|| row.get("c"))
            .and_then(|p| {
                p.as_f64()
                    .or_else(|| p.as_str().and_then(|s| s.parse::<f64>().ok()))
            })
            .ok_or_else(|| ParseError::Malformed("missing price".into()))?;
        let change_pct = row
            .get("priceChangePercent")
            .or_else(|| row.get("P"))
            .and_then(|p| {
                p.as_f64()
                    .or_else(|| p.as_str().and_then(|s| s.parse::<f64>().ok()))
            })
            .unwrap_or(0.0);
        let volume = row
            .get("volume")
            .or_else(|| row.get("v"))
            .and_then(|p| {
                p.as_f64()
                    .or_else(|| p.as_str().and_then(|s| s.parse::<f64>().ok()))
            })
            .unwrap_or(0.0);
        let polarity = (change_pct / 2.0).clamp(-1.0, 1.0);
        let ticker = symbol.replace("USDT", "").replace("USDC", "");
        out.push(ParsedSignal {
            title: format!("{symbol} {price:.2} USDT ({change_pct:+.2}%)"),
            url: format!("https://www.binance.com/en/trade/{ticker}_USDT"),
            published_at: String::new(),
            ticker_hints: vec![format!("{}-{}", ticker, "USDT")],
            polarity_hint: polarity,
            summary: format!("{symbol}: {price:.2} USDT, 24h change {change_pct:+.2}%"),
            payload_json: serde_json::json!({
                "symbol": symbol,
                "price": price,
                "price_change_pct": change_pct,
                "volume_24h": volume,
            })
            .to_string(),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("no binance ticker rows".into()));
    }
    Ok(out)
}

/// Milliseconds since epoch -> `2026-11-27T09:00` (UTC).
fn iso_from_epoch_ms(ms: i64) -> String {
    let Some(dt) = chrono::DateTime::from_timestamp_millis(ms) else {
        return String::new();
    };
    dt.format("%Y-%m-%dT%H:%M").to_string()
}

// ---------------------------------------------------------------------------
// data.go.kr customs trade XML (monthly HS / 10-day)
// ---------------------------------------------------------------------------

/// Parses data.go.kr customs trade XML (`c05_customs_hs_monthly`,
/// `c05_customs_10d`, `c06_battery_materials`).
///
/// Healthy shape: `<item>` blocks with `statKor`(item name), `hsSgn`
/// (HS code), `year`/`month`, `expduty`(export USD), `impduty` (import
/// USD), `balpaymentsduty` (balance). Error shape:
/// `OpenAPI_ServiceResponse` with `errMsg` (e.g. SERVICE_KEY_IS_NULL).
pub fn parse_customs_trade_xml(xml: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    if xml.contains("OpenAPI_ServiceResponse") {
        let msg = xml
            .split("<errMsg>")
            .nth(1)
            .and_then(|s| s.split("</errMsg>").next())
            .unwrap_or("unknown customs API error");
        return Err(ParseError::Malformed(format!("data.go.kr error: {msg}")));
    }
    let items = crate::rss::xml_blocks(xml, "item");
    if items.is_empty() {
        return Err(ParseError::Malformed("no <item> in customs XML".into()));
    }
    let mut out = Vec::new();
    for block in items {
        let get = |tag: &str| -> String { crate::rss::xml_element(block, tag).unwrap_or_default() };
        let stat_kor = get("statKor");
        let hs = get("hsSgn");
        let year = get("year");
        let month = get("month");
        let exp = get("expduty").replace(',', "").parse::<f64>().ok();
        let imp = get("impduty").replace(',', "").parse::<f64>().ok();
        if stat_kor.is_empty() || hs.is_empty() {
            continue;
        }
        let published = if year.len() == 4 && !month.is_empty() {
            format!("{year}-{month}")
        } else {
            String::new()
        };
        // 무역수지(수출-수입) 방향이 곧 극성.
        let polarity = match (exp, imp) {
            (Some(e), Some(i)) => ((e - i) / (e.max(i).max(1.0))).clamp(-1.0, 1.0),
            (Some(_), None) => 0.3,
            (None, Some(_)) => -0.3,
            (None, None) => 0.0,
        };
        let summary = format!("{stat_kor} HS{hs} {published}: 수출 {exp:?} / 수입 {imp:?} USD");
        out.push(ParsedSignal {
            title: format!("{stat_kor} HS{hs} {published} 무역수지"),
            url: "https://tradedata.go.kr".to_string(),
            published_at: published,
            ticker_hints: quality::extract_ticker_hints(&format!("{stat_kor} {hs}")),
            polarity_hint: polarity,
            summary,
            payload_json: serde_json::json!({
                "stat_kor": stat_kor,
                "hs_code": hs,
                "year": year,
                "month": month,
                "export_usd": exp,
                "import_usd": imp,
            })
            .to_string(),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("no customs item rows".into()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// odcloud stock price info (KRX daily)
// ---------------------------------------------------------------------------

/// Parses the odcloud `StockPriceInformationSvc` JSON
/// (`c08_fsc_stock_price`): `currentPrice`, `openPrice`, `highPrice`,
/// `lowPrice`, `listedShareCount`, `marketColumnName`(코스피/코스닥),
/// `itemCodeName`(종목명), `basDt`(YYYYMMDD).
pub fn parse_stock_price_info(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let rows = v
        .get("data")
        .and_then(|d| d.get("row"))
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing data.row".into()))?;
    let mut out = Vec::new();
    for row in rows {
        let name = row
            .get("itemCodeName")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let code = row
            .get("itemCode")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let close = row
            .get("currentPrice")
            .and_then(Value::as_str)
            .and_then(|s| s.replace(',', "").parse::<f64>().ok())
            .or_else(|| row.get("currentPrice").and_then(Value::as_f64));
        let open = row
            .get("openPrice")
            .and_then(Value::as_str)
            .and_then(|s| s.replace(',', "").parse::<f64>().ok())
            .or_else(|| row.get("openPrice").and_then(Value::as_f64));
        if name.is_empty() || close.is_none() {
            continue;
        }
        let close = close.unwrap_or_default();
        let open = open.unwrap_or(close);
        let market = row
            .get("marketColumnName")
            .and_then(Value::as_str)
            .unwrap_or("");
        let bas_dt = row
            .get("basDt")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let change_pct = if open.abs() > f64::EPSILON {
            (close - open) / open.abs() * 100.0
        } else {
            0.0
        };
        let hints = {
            let mut hints = if code.is_empty() {
                Vec::new()
            } else {
                vec![format!("KRX-{code}")]
            };
            hints.extend(quality::extract_ticker_hints(name));
            hints
        };
        out.push(ParsedSignal {
            title: format!("{name} {close:.0} KRW ({change_pct:+.2}%)"),
            url: format!("https://data.go.kr/data/15094808/openapi.do?q={code}"),
            published_at: iso_from_yyyymmdd(&bas_dt),
            ticker_hints: hints,
            polarity_hint: (change_pct / 5.0).clamp(-1.0, 1.0),
            summary: format!(
                "{name} [{market}]: close {close:.0} KRW, open {open:.0}, {change_pct:+.2}%"
            ),
            payload_json: serde_json::to_string(row).unwrap_or_else(|_| "{}".to_string()),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("no stock price rows".into()));
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Open DART list
// ---------------------------------------------------------------------------

/// Parses the Open DART `list.json` disclosure list.
///
/// `status == "000"` is healthy; `list[]` rows carry `corp_code`,
/// `stock_code`, `report_nm`, `rcept_no`, `corp_name`, `rcept_dt`, `rm`.
pub fn parse_opendart_list(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let status = need_str(&v, &["status"])?;
    if status != "000" {
        let msg = v
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown DART error");
        return Err(ParseError::Malformed(format!(
            "DART status {status}: {msg}"
        )));
    }
    let list = v
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing list".to_string()))?;
    let mut out = Vec::new();
    for row in list {
        let corp_name = row
            .get("corp_name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let _corp_code = row
            .get("corp_code")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let stock_code = row
            .get("stock_code")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let report_nm = row
            .get("report_nm")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let rcept_no = row
            .get("rcept_no")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let rcept_dt = row
            .get("rcept_dt")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let corp_cls = row.get("corp_cls").and_then(Value::as_str).unwrap_or("");
        let url = format!("https://dart.fss.or.kr/dsaf007/main.do?rcpNo={rcept_no}");
        out.push(ParsedSignal {
            title: format!("{corp_name}: {report_nm}"),
            url,
            published_at: iso_from_yyyymmdd(rcept_dt),
            ticker_hints: if stock_code.is_empty() {
                Vec::new()
            } else {
                vec![format!("KRX-{}", stock_code)]
            },
            polarity_hint: dart_report_polarity(report_nm),
            summary: format!("{corp_name} ({corp_cls}) {report_nm} — rcept {rcept_no}"),
            payload_json: serde_json::to_string(row).unwrap_or_else(|_| "{}".to_string()),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("empty DART list".to_string()));
    }
    Ok(out)
}

/// Keyword polarity for DART report names (mirrors the C09 지뢰 감시
/// keyword routes in the route spec).
fn dart_report_polarity(report_nm: &str) -> f64 {
    if contains_any(
        report_nm,
        &[
            "유상증자",
            "전환사채",
            "교환사채",
            "주권매매거래정지",
            "상장폐지",
        ],
    ) {
        return -1.0;
    }
    if contains_any(report_nm, &["감사의견", "소송", "회생", "관리종목"]) {
        return -0.7;
    }
    if contains_any(report_nm, &["공급계약", "수주", "자사주", "신규시설"]) {
        return 0.8;
    }
    if contains_any(report_nm, &["배당", "분기보고서", "사업보고서"]) {
        return 0.1;
    }
    0.0
}

fn contains_any(hay: &str, needles: &[&str]) -> bool {
    needles.iter().any(|n| hay.contains(n))
}

// ---------------------------------------------------------------------------
// Open DART financials + valuation
// ---------------------------------------------------------------------------

/// Valuation metrics computed from DART financials plus a live price.
///
/// KRX Open API does not provide PER/PBR (`c08_opendart_financials.spec.json`
/// `derived_per_pbr_route`), so the cockpit derives them here.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct ValuationMetrics {
    /// Earnings per share (KRW).
    pub eps: f64,
    /// Book value per share (KRW).
    pub bps: f64,
    /// Price / earnings.
    pub per: f64,
    /// Price / book.
    pub pbr: f64,
}

/// Computes EPS/BPS/PER/PBR; `None` when any denominator is non-positive.
pub fn compute_valuation(
    net_income_krw: f64,
    total_equity_krw: f64,
    shares_outstanding: f64,
    share_price: f64,
) -> Option<ValuationMetrics> {
    if shares_outstanding <= 0.0 || share_price <= 0.0 {
        return None;
    }
    let eps = net_income_krw / shares_outstanding;
    let bps = total_equity_krw / shares_outstanding;
    if eps <= 0.0 || bps <= 0.0 {
        return None;
    }
    Some(ValuationMetrics {
        eps,
        bps,
        per: share_price / eps,
        pbr: share_price / bps,
    })
}

/// Parses the Open DART `fnlttSinglAcntAll.json` response and extracts the
/// fields the PER/PBR derivation needs.
pub fn parse_opendart_financials(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let status = need_str(&v, &["status"])?;
    if status != "000" {
        let msg = v
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("unknown DART error");
        return Err(ParseError::Malformed(format!(
            "DART status {status}: {msg}"
        )));
    }
    let list = v
        .get("list")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing list".to_string()))?;
    let mut net_income = None;
    let mut equity = None;
    for row in list {
        let sj_div = row.get("sj_div").and_then(Value::as_str).unwrap_or("");
        let account_nm = row
            .get("account_nm")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let amount = row
            .get("thstrm_amount")
            .and_then(Value::as_str)
            .and_then(|s| s.replace(',', "").parse::<f64>().ok())
            .or_else(|| row.get("thstrm_amount").and_then(Value::as_f64));
        let amount = match amount {
            Some(a) => a,
            None => continue,
        };
        if sj_div == "IS" && account_nm.contains("당기순이익") && net_income.is_none() {
            net_income = Some(amount);
        }
        if sj_div == "BS" && account_nm.contains("자본총계") && equity.is_none() {
            equity = Some(amount);
        }
    }
    if net_income.is_none() && equity.is_none() {
        return Err(ParseError::Malformed(
            "no 당기순이익 or 자본총계 rows".to_string(),
        ));
    }
    let ni = net_income.unwrap_or(0.0);
    let eq = equity.unwrap_or(0.0);
    Ok(vec![ParsedSignal {
        title: format!(
            "DART 재무제표: 당기순이익 {} / 자본총계 {}",
            fmt_krw(ni),
            fmt_krw(eq)
        ),
        url: "https://opendart.fss.or.kr/api/fnlttSinglAcntAll.json".to_string(),
        published_at: String::new(),
        ticker_hints: Vec::new(),
        polarity_hint: if ni < 0.0 { -0.5 } else { 0.2 },
        summary: format!(
            "net_income_krw={}, total_equity_krw={} (feed into compute_valuation)",
            ni, eq
        ),
        payload_json: serde_json::json!({
            "net_income_krw": ni,
            "total_equity_krw": eq,
        })
        .to_string(),
    }])
}

/// Formats a KRW amount compactly (억/조 units).
fn fmt_krw(v: f64) -> String {
    let abs = v.abs();
    if abs >= 1e12 {
        format!("{:.1}조", v / 1e12)
    } else if abs >= 1e8 {
        format!("{:.1}억", v / 1e8)
    } else {
        format!("{v:.0}")
    }
}

// ---------------------------------------------------------------------------
// Naver news
// ---------------------------------------------------------------------------

/// Parses the Naver search `news.json` response; titles/descriptions carry
/// HTML tags (`&lt;b&gt;`) that must be stripped.
pub fn parse_naver_news(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let items = v
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing items".to_string()))?;
    let mut out = Vec::new();
    for item in items {
        let raw_title = item
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let title = strip_html_tags(raw_title);
        let link = item.get("link").and_then(Value::as_str).unwrap_or("");
        let originallink = item
            .get("originallink")
            .and_then(Value::as_str)
            .unwrap_or("");
        let description = strip_html_tags(
            item.get("description")
                .and_then(Value::as_str)
                .unwrap_or_default(),
        );
        let pub_date = item
            .get("pubDate")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if link.is_empty() || quality::is_noise_headline(&title) {
            continue;
        }
        out.push(ParsedSignal {
            title: title.clone(),
            url: if originallink.is_empty() {
                link.to_string()
            } else {
                originallink.to_string()
            },
            published_at: rfc2822_to_iso(pub_date),
            ticker_hints: quality::extract_ticker_hints(&format!("{title} {description}")),
            polarity_hint: quality::estimate_polarity(&format!("{title} {description}")),
            summary: description,
            payload_json: serde_json::to_string(item).unwrap_or_else(|_| "{}".to_string()),
        });
    }
    if out.is_empty() {
        return Err(ParseError::Malformed("empty items".to_string()));
    }
    Ok(out)
}

/// Removes HTML tags and entities from Naver snippets.
fn strip_html_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut depth = 0usize;
    for c in s.chars() {
        match c {
            '<' => depth += 1,
            '>' => depth = depth.saturating_sub(1),
            _ if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out.replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ")
}

/// `Tue, 27 Nov 2026 09:00:00 +0900` -> `2026-11-27T09:00` (best effort).
fn rfc2822_to_iso(s: &str) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() >= 5 {
        let day = parts[1];
        let mon = MONTHS.iter().position(|m| *m == parts[2]);
        let year = parts[3];
        let time = parts[4];
        if let (Some(mi), Ok(d)) = (mon, day.parse::<u32>()) {
            if year.len() == 4 {
                let hhmm: String = time.chars().take(5).collect();
                return format!("{year}-{:02}-{d:02}T{hhmm}", mi + 1);
            }
        }
    }
    s.to_string()
}

/// Mild keyword polarity for Korean news headlines.
#[allow(dead_code)]
fn naver_title_polarity(title: &str) -> f64 {
    if contains_any(
        title,
        &["유상증자", "전환사채", "관리종목", "하한가", "급락"],
    ) {
        return -0.7;
    }
    if contains_any(title, &["수주", "공급계약", "상한가", "급등", "자사주"]) {
        return 0.6;
    }
    0.0
}

// ---------------------------------------------------------------------------
// FRED observations JSON, BOK ECOS, Korea Exim FX, EIA v2
// ---------------------------------------------------------------------------

fn json_number(v: &Value) -> Option<f64> {
    if let Some(n) = v.as_f64() {
        return Some(n);
    }
    let raw = v.as_str()?.replace(',', "");
    let raw = raw.trim();
    if raw.is_empty() || raw == "." {
        return None;
    }
    raw.parse().ok()
}

fn number_at(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(json_number)
}

fn str_at<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

/// Parses a FRED `series/observations` JSON document (`observations[]`).
pub fn parse_fred_api(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let obs = v
        .get("observations")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing observations".into()))?;
    let mut points: Vec<(String, f64)> = Vec::new();
    for row in obs {
        let Some(value) = number_at(row, "value") else {
            continue;
        };
        points.push((str_at(row, "date").to_string(), value));
    }
    let Some((date, value)) = points.first() else {
        return Ok(Vec::new());
    };
    let polarity = points.get(1).map_or(0.0, |(_, prev)| {
        if prev.abs() > f64::EPSILON {
            clamp1((value - prev) / prev.abs())
        } else {
            0.0
        }
    });
    Ok(vec![ParsedSignal {
        title: format!("FRED {value} ({date})"),
        url: "https://api.stlouisfed.org/fred/series/observations".into(),
        published_at: date.clone(),
        ticker_hints: Vec::new(),
        polarity_hint: polarity,
        summary: format!("FRED observation {value} on {date}"),
        payload_json: serde_json::json!({
            "date": date,
            "value": value,
        })
        .to_string(),
    }])
}

fn ecos_rows(v: &Value) -> Result<Vec<&Value>, ParseError> {
    let row = v
        .get("StatisticSearch")
        .and_then(|s| s.get("row"))
        .ok_or_else(|| ParseError::Malformed("missing StatisticSearch.row".into()))?;
    match row {
        Value::Array(rows) => Ok(rows.iter().collect()),
        other @ Value::Object(_) => Ok(vec![other]),
        _ => Err(ParseError::Malformed(
            "StatisticSearch.row is not a list".into(),
        )),
    }
}

/// Parses a Bank of Korea ECOS `StatisticSearch` document.
pub fn parse_bok_ecos(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let rows = ecos_rows(&v)?;
    let mut out = Vec::new();
    for row in rows {
        let Some(value) = number_at(row, "DATA_VALUE") else {
            continue;
        };
        let stat = str_at(row, "STAT_CODE");
        let item = str_at(row, "ITEM_CODE1");
        let time = str_at(row, "TIME");
        out.push(ParsedSignal {
            title: format!("ECOS {stat} {item} {time} {value}"),
            url: "https://ecos.bok.or.kr/api/StatisticSearch".into(),
            published_at: time.to_string(),
            ticker_hints: Vec::new(),
            polarity_hint: 0.0,
            summary: format!("BOK ECOS {stat}/{item} = {value} at {time}"),
            payload_json: serde_json::json!({
                "STAT_CODE": stat,
                "ITEM_CODE1": item,
                "TIME": time,
                "DATA_VALUE": value,
            })
            .to_string(),
        });
    }
    Ok(out)
}

/// Parses the Korea Exim exchange-rate JSON array.
pub fn parse_korea_exim_fx(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let rows = v
        .as_array()
        .ok_or_else(|| ParseError::Malformed("korea exim payload is not an array".into()))?;
    let mut out = Vec::new();
    for row in rows {
        let unit = str_at(row, "cur_unit");
        if unit.is_empty() {
            continue;
        }
        let Some(rate) = number_at(row, "deal_bas_r") else {
            continue;
        };
        let name = str_at(row, "cur_nm");
        out.push(ParsedSignal {
            title: format!("{unit} {rate}"),
            url: "https://oapi.koreaexim.go.kr/site/program/financial/exchangeJSON".into(),
            published_at: String::new(),
            ticker_hints: vec![unit.to_string()],
            polarity_hint: 0.0,
            summary: format!("{name} {unit} base rate {rate}"),
            payload_json: serde_json::json!({
                "cur_unit": unit,
                "cur_nm": name,
                "deal_bas_r": rate,
                "ttb": str_at(row, "ttb"),
                "tts": str_at(row, "tts"),
            })
            .to_string(),
        });
    }
    Ok(out)
}

/// Parses an EIA v2 `response.data` document.
pub fn parse_eia_api(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let data = v
        .get("response")
        .and_then(|r| r.get("data"))
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing response.data".into()))?;
    let mut out = Vec::new();
    for row in data {
        let Some(value) = number_at(row, "value") else {
            continue;
        };
        let period = str_at(row, "period");
        let series = str_at(row, "series");
        let units = str_at(row, "units");
        out.push(ParsedSignal {
            title: format!("EIA {series} {period} {value} {units}"),
            url: "https://api.eia.gov/v2/".into(),
            published_at: period.to_string(),
            ticker_hints: if series.is_empty() {
                Vec::new()
            } else {
                vec![series.to_string()]
            },
            polarity_hint: 0.0,
            summary: format!("EIA {series} {value} {units} ({period})"),
            payload_json: serde_json::json!({
                "period": period,
                "value": value,
                "series": series,
                "units": units,
            })
            .to_string(),
        });
    }
    Ok(out)
}

/// Parses a US Treasury Fiscal Data `data[]` page.
///
/// Each row becomes one signal. `record_date` is the observation date and
/// `avg_interest_rate_amt` is the average rate on that security.
pub fn parse_fiscal_data(json_str: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let v: Value = serde_json::from_str(json_str)?;
    let rows = v
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| ParseError::Malformed("missing data".to_string()))?;
    if rows.is_empty() {
        return Err(ParseError::Malformed("empty data".to_string()));
    }
    let mut out = Vec::new();
    for row in rows.iter().take(20) {
        let date = row.get("record_date").and_then(Value::as_str).unwrap_or("");
        let security = row
            .get("security_desc")
            .and_then(Value::as_str)
            .unwrap_or("Treasury");
        let rate = row
            .get("avg_interest_rate_amt")
            .and_then(Value::as_str)
            .unwrap_or("");
        out.push(ParsedSignal {
            title: format!("US Treasury {security} avg rate {rate}%"),
            url: "https://fiscaldata.treasury.gov/datasets/average-interest-rates-treasury-securities/"
                .to_string(),
            published_at: date.to_string(),
            ticker_hints: Vec::new(),
            polarity_hint: 0.0,
            summary: format!("{security} average interest rate {rate}% on {date}"),
            payload_json: row.to_string(),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SSE SCFI shape per `seongyeong_http_probes.evidence.json`
    /// (2026-11-27, SCFI 3569.5377 prev 3503.7828 +1.8767%).
    const SCFI: &str = r#"{"status":"OK","msg":null,"data":{"currentDate":"2026-11-27","lastDate":"2026-11-20","display":null,"lineDataList":[
        {"dataItemTypeName":"SCFI_T","properties":{"lineName_EN":"Shanghai Containerized Freight Index","unit_EN":"points"},"currentContent":3569.5377,"lastContent":3503.7828,"absolute":65.7549,"percentage":1.8767},
        {"dataItemTypeName":"SCFI_L1","properties":{"lineName_EN":"Shanghai - Rotterdam","unit_EN":"USD/TEU"},"currentContent":null,"lastContent":2100.0,"absolute":null,"percentage":null}
    ]}}"#;

    #[test]
    fn sse_scfi_parses_and_handles_null() {
        let out = parse_sse_scfi(SCFI).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].published_at, "2026-11-27");
        assert_eq!(out[0].ticker_hints, vec!["SCFI_T"]);
        assert!(out[0].polarity_hint > 0.0);
        assert!(out[0].summary.contains("3569.5"));
        // null currentContent -> neutral, not published
        assert_eq!(out[1].polarity_hint, 0.0);
        assert!(out[1].summary.contains("not published"));
    }

    #[test]
    fn sse_scfi_rejects_missing_data() {
        assert!(parse_sse_scfi("{\"status\":\"ERR\"}").is_err());
    }

    /// SEC EDGAR shape per `seongyeong_http_probes.evidence.json` (NVDA).
    const SEC: &str = r#"{"cik":"0001045810","name":"NVIDIA CORP","tickers":["NVDA"],"filings":{"recent":{
        "accessionNumber":["0001045810-26-000123","0001045810-26-000122"],
        "filingDate":["2026-11-27","2026-11-20"],
        "form":["8-K","S-1"],
        "primaryDocument":["a.htm","b.htm"],
        "reportDate":["2026-11-25","2026-10-31"]
    }}}"#;

    #[test]
    fn sec_edgar_parses_parallel_arrays() {
        let out = parse_sec_edgar_submissions(SEC).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].ticker_hints, vec!["NVDA"]);
        assert!(out[0].title.contains("NVIDIA CORP"));
        assert!(out[0].url.ends_with("/0001045810-26-000123/a.htm"));
        assert_eq!(out[0].published_at, "2026-11-27");
        assert_eq!(out[0].polarity_hint, 0.3);
        assert_eq!(out[1].polarity_hint, -0.2); // S-1
    }

    #[test]
    fn sec_edgar_rejects_missing_filings() {
        assert!(parse_sec_edgar_submissions("{\"cik\":\"1\"}").is_err());
    }

    /// Yahoo chart shape per `sumin_http_probe.evidence.json` (^GSPC).
    const YAHOO: &str = r#"{"chart":{"result":[{"meta":{"currency":"USD","symbol":"^GSPC","regularMarketPrice":6168.23,"chartPreviousClose":6100.00,"exchangeName":"SNP"},"timestamp":[1,2]}],"error":null}}"#;

    #[test]
    fn yahoo_chart_parses_and_computes_change() {
        let out = parse_yahoo_chart(YAHOO).expect("ok");
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].ticker_hints, vec!["^GSPC"]);
        assert!(out[0].summary.contains("+1.12%"));
        assert!(out[0].polarity_hint > 0.0);
        assert!(out[0].payload_json.contains("\"change_pct\""));
    }

    #[test]
    fn yahoo_chart_down_move_is_negative() {
        let down = r#"{"chart":{"result":[{"meta":{"symbol":"SOXX","regularMarketPrice":200.0,"chartPreviousClose":210.0,"currency":"USD"}}]}}"#;
        let out = parse_yahoo_chart(down).expect("ok");
        assert!(out[0].polarity_hint < 0.0);
        assert!(out[0]
            .url
            .starts_with("https://finance.yahoo.com/quote/SOXX"));
    }

    /// openFDA shape per `jonghwan_http_probe_results.json#c07_openfda_drugsfda`.
    const OPENFDA: &str = r#"{"meta":{"disclaimer":"open.fda.gov"},"results":[
        {"application_number":"N208288","submissions":[{"submission_type":"ORIG-1","submission_status":"APPROVED","submission_status_date":"20261120"}],
         "openfda":{"brand_name":["KEYTRUDA"],"manufacturer_name":["MERCK SHARP DOHME"]}},
        {"application_number":"N123456","submissions":[{"submission_type":"SUPPL-3","submission_status":"APPROVED","submission_status_date":"20261125"}],
         "openfda":{"brand_name":["OPDIVO"],"manufacturer_name":["BRISTOL MYERS SQUIBB"]}}
    ]}"#;

    #[test]
    fn openfda_parses_results() {
        let out = parse_openfda_drugs(OPENFDA).expect("ok");
        assert_eq!(out.len(), 2);
        assert!(out[0].title.contains("KEYTRUDA"));
        assert!(out[0].title.contains("MERCK"));
        assert_eq!(out[1].published_at, "2026-11-25");
        assert_eq!(out[0].polarity_hint, 0.3);
    }

    /// ClinicalTrials v2 shape per `jonghwan_http_probe_results.json`.
    const CT: &str = r#"{"studies":[
        {"protocolSection":{"identificationModule":{"nctId":"NCT06900001","briefTitle":"Phase 3 KRAS G12C inhibitor study","organization":{"fullName":"Sample Bio"}},"statusModule":{"overallStatus":"RECRUITING"}}},
        {"protocolSection":{"identificationModule":{"nctId":"NCT06900002","briefTitle":"Failed oncology trial","organization":{"fullName":"Other Bio"}},"statusModule":{"overallStatus":"TERMINATED"}}}
    ]}"#;

    #[test]
    fn clinicaltrials_parses_status_polarity() {
        let out = parse_clinicaltrials_v2(CT).expect("ok");
        assert_eq!(out.len(), 2);
        assert!(out[0].title.starts_with("NCT06900001 [RECRUITING]"));
        assert_eq!(out[0].polarity_hint, 0.2);
        assert_eq!(out[1].polarity_hint, -0.6);
        assert_eq!(out[0].url, "https://clinicaltrials.gov/study/NCT06900001");
    }

    #[test]
    fn clinicaltrials_rejects_empty() {
        assert!(parse_clinicaltrials_v2("{\"studies\":[]}").is_err());
    }

    /// DART list shape per `jonghwan_http_probe_results.json#c09_opendart_list_nokeY_ping`
    /// (status 000 with rows).
    const DART_LIST: &str = r#"{"status":"000","message":"normal","page_no":1,"total_count":2,"total_pages":1,"list":[
        {"corp_code":"00126380","corp_name":"삼성전자","corp_cls":"Y","stock_code":"005930","report_nm":"유상증자 결정","rcept_no":"20261127001173","rcept_dt":"20261127","rm":"memo"},
        {"corp_code":"00258801","corp_name":"현대차","corp_cls":"Y","stock_code":"005380","report_nm":"공급계약 체결","rcept_no":"20261127001174","rcept_dt":"20261127","rm":null}
    ]}"#;

    #[test]
    fn opendart_list_requires_status_000() {
        let bad = r#"{"status":"011","message":"등록되지 않은 인증키입니다."}"#;
        let err = parse_opendart_list(bad).unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
        let _ = DART_LIST;
    }

    #[test]
    fn opendart_list_parses_rows() {
        let out = parse_opendart_list(DART_LIST).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "삼성전자: 유상증자 결정");
        assert_eq!(out[0].ticker_hints, vec!["KRX-005930"]);
        assert_eq!(out[0].published_at, "2026-11-27");
        assert_eq!(out[0].polarity_hint, -1.0);
        assert_eq!(out[1].polarity_hint, 0.8);
        assert!(out[0].url.contains("rcpNo=20261127001173"));
    }

    #[test]
    fn opendart_list_empty_list_errors() {
        let empty = r#"{"status":"000","message":"normal","list":[]}"#;
        assert!(parse_opendart_list(empty).is_err());
    }

    /// DART financials shape (`fnlttSinglAcntAll`).
    const DART_FIN: &str = r#"{"status":"000","message":"normal","list":[
        {"sj_div":"BS","account_nm":"자본총계","thstrm_amount":"404,136,000,000,000"},
        {"sj_div":"IS","account_nm":"당기순이익","thstrm_amount":"34,900,000,000,000"},
        {"sj_div":"IS","account_nm":"매출액","thstrm_amount":"300,000,000,000,000"}
    ]}"#;

    #[test]
    fn opendart_financials_extracts_fields() {
        let out = parse_opendart_financials(DART_FIN).expect("ok");
        assert_eq!(out.len(), 1);
        assert!(out[0].title.contains("당기순이익"));
        assert!(out[0]
            .payload_json
            .contains("\"net_income_krw\":34900000000000"));
        assert!(out[0]
            .payload_json
            .contains("\"total_equity_krw\":404136000000000"));
        assert!(out[0].polarity_hint > 0.0);
    }

    #[test]
    fn opendart_financials_requires_status_000() {
        let bad = r#"{"status":"013","message":"조회된 데이타가 없습니다."}"#;
        let err = parse_opendart_financials(bad).unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    #[test]
    fn compute_valuation_happy_path() {
        // 삼성전자 규모: NI 34.9조, equity 404.1조, 5.97B shares, price 90k.
        let v = compute_valuation(
            34_900_000_000_000.0,
            404_136_000_000_000.0,
            5_969_782_550.0,
            90_000.0,
        )
        .expect("some");
        assert!((v.eps - 5846.06).abs() < 1.0);
        assert!((v.bps - 67696.94).abs() < 1.0);
        assert!((v.per - 90_000.0 / v.eps).abs() < 1e-9);
        assert!((v.pbr - 90_000.0 / v.bps).abs() < 1e-9);
    }

    #[test]
    fn compute_valuation_rejects_bad_inputs() {
        // zero shares
        assert!(compute_valuation(100.0, 100.0, 0.0, 10.0).is_none());
        // negative price
        assert!(compute_valuation(100.0, 100.0, 10.0, -1.0).is_none());
        // negative income (eps <= 0)
        assert!(compute_valuation(-100.0, 100.0, 10.0, 10.0).is_none());
        // zero equity (bps <= 0)
        assert!(compute_valuation(100.0, 0.0, 10.0, 10.0).is_none());
    }

    /// Naver news shape (`c09_naver_news_api.spec.json`).
    const NAVER: &str = r#"{"lastBuildDate":"Thu, 27 Nov 2026 21:00:00 +0900","total":2,"start":1,"display":2,"items":[
        {"title":"<b>삼성전자</b> 유상증자설에 주가 급락","originallink":"https://news.example.com/a","link":"https://news.example.com/a?ref=naver","description":"<b>삼성전자</b>가 유상증자 관련 입장을 내놓았다.","pubDate":"Thu, 27 Nov 2026 09:30:00 +0900"},
        {"title":"현대차, <b>공급계약</b> 체결","originallink":"","link":"https://news.example.com/b","description":"현대차가 대규모 계약을 체결했다.","pubDate":"Thu, 26 Nov 2026 18:00:00 +0900"}
    ]}"#;

    #[test]
    fn naver_news_strips_html_and_parses() {
        let out = parse_naver_news(NAVER).expect("ok");
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "삼성전자 유상증자설에 주가 급락");
        assert!(!out[0].title.contains('<'));
        assert_eq!(out[0].published_at, "2026-11-27T09:30");
        assert_eq!(out[0].polarity_hint, -0.5);
        assert_eq!(out[1].polarity_hint, 0.5);
        // originallink preferred when present
        assert_eq!(out[0].url, "https://news.example.com/a");
        // falls back to link when originallink empty
        assert_eq!(out[1].url, "https://news.example.com/b");
    }

    #[test]
    fn naver_news_rejects_empty() {
        assert!(parse_naver_news("{\"items\":[]}").is_err());
    }

    #[test]
    fn fred_bok_exim_and_eia_parse_real_shapes() {
        let fred = parse_fred_api(
            r#"{"observations":[{"date":"2026-11-26","value":"4.25"},{"date":"2026-11-25","value":"4.20"},{"date":"2026-11-24","value":"."}]}"#,
        )
        .expect("fred");
        assert_eq!(fred.len(), 1);
        assert!(fred[0].title.contains("4.25"));
        assert_eq!(fred[0].published_at, "2026-11-26");
        assert!(fred[0].polarity_hint > 0.0);

        let bok = parse_bok_ecos(
            r#"{"StatisticSearch":{"list_total_count":1,"row":[{"STAT_CODE":"722Y001","ITEM_CODE1":"0101000","TIME":"202511","DATA_VALUE":"2.50"}]}}"#,
        )
        .expect("bok");
        assert_eq!(bok.len(), 1);
        assert!(bok[0].title.contains("722Y001"));
        assert_eq!(bok[0].published_at, "202511");

        let fx = parse_korea_exim_fx(
            r#"[{"cur_unit":"USD","cur_nm":"미국 달러","deal_bas_r":"1,380.50","ttb":"1,367.10","tts":"1,393.90"}]"#,
        )
        .expect("fx");
        assert_eq!(fx.len(), 1);
        assert_eq!(fx[0].ticker_hints, vec!["USD"]);
        assert!(fx[0].title.contains("1380.5"));

        let eia = parse_eia_api(
            r#"{"response":{"total":"1","data":[{"period":"2026-10","value":78.5,"series":"PET.RWTC","units":"dollars per barrel"}]}}"#,
        )
        .expect("eia");
        assert_eq!(eia.len(), 1);
        assert_eq!(eia[0].ticker_hints, vec!["PET.RWTC"]);
        assert_eq!(eia[0].published_at, "2026-10");
        assert!(eia[0].summary.contains("78.5"));
    }
}
