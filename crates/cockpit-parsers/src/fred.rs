//! FRED CSV multi-series parsing and URL splitting.
//!
//! `https://fred.stlouisfed.org/graph/fredgraph.csv?id=A,B` returns CSV for
//! up to ~4 series; requesting 7 at once flips the response to
//! `application/zip` (real probe: `rea-evidence/sumin_http_probe.evidence.json#run2 fred_csv_multi7`,
//! content_type `application/zip`). Splitting into chunks of at most 2
//! series keeps every request CSV (`application/csv` confirmed for 1..=2
//! series).

use crate::{ParseError, ParsedSignal};

/// Maximum series per request so fredgraph.csv stays CSV, not zip.
pub const MAX_SERIES_PER_REQUEST: usize = 2;

/// Series `c01_fred_csv` already names, in collection order.
///
/// [`split_fred_series_urls`] is the only splitter. Each URL keeps at most
/// [`MAX_SERIES_PER_REQUEST`] ids so the body stays CSV.
pub const FRED_CSV_SERIES: &[&str] = &[
    "DGS10",
    "DGS2",
    "FEDFUNDS",
    "CPIAUCSL",
    "PCEPI",
    "PAYEMS",
    "BAMLH0A0HYM2",
];

/// Splits series ids into fredgraph.csv URLs with at most
/// [`MAX_SERIES_PER_REQUEST`] series each.
///
/// ```ignore
/// split_fred_series_urls(&["DGS10", "DGS2", "FEDFUNDS"])
/// // -> ["https://fred.stlouisfed.org/graph/fredgraph.csv?id=DGS10,DGS2",
/// //     "https://fred.stlouisfed.org/graph/fredgraph.csv?id=FEDFUNDS"]
/// ```
pub fn split_fred_series_urls(series_ids: &[&str]) -> Vec<String> {
    series_ids
        .chunks(MAX_SERIES_PER_REQUEST)
        .map(|chunk| {
            format!(
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id={}",
                chunk.join(",")
            )
        })
        .collect()
}

/// Parses a fredgraph.csv payload with header
/// `observation_date,S1[,S2...]` and one row per date.
///
/// Missing observations are `.` (FRED convention) or empty strings. The
/// newest two non-missing rows per series drive a directional
/// `polarity_hint`: +0.5 for a rise, -0.5 for a fall, scaled by the
/// relative change (capped at ±1.0).
pub fn parse_fred_multi_csv(csv: &str, source_url: &str) -> Result<Vec<ParsedSignal>, ParseError> {
    let mut lines = csv.lines().filter(|l| !l.trim().is_empty());
    let header = lines
        .next()
        .ok_or_else(|| ParseError::Malformed("empty CSV".to_string()))?;
    let cols: Vec<&str> = header.split(',').map(str::trim).collect();
    if cols.is_empty() || cols[0] != "observation_date" {
        return Err(ParseError::Malformed(format!(
            "unexpected header: {header:?}"
        )));
    }
    let series = &cols[1..];
    if series.is_empty() {
        return Err(ParseError::Malformed("no series columns".to_string()));
    }

    // Per series: (date, value) history, oldest -> newest.
    let mut history: Vec<Vec<(String, f64)>> = vec![Vec::new(); series.len()];
    for line in lines {
        let fields: Vec<&str> = line.split(',').map(str::trim).collect();
        if fields.len() < 1 + series.len() {
            continue; // ragged tail row
        }
        let date = fields[0].to_string();
        for (i, _col) in series.iter().enumerate() {
            let raw = fields[i + 1];
            if let Some(v) = parse_fred_number(raw) {
                history[i].push((date.clone(), v));
            }
        }
    }

    let mut out = Vec::with_capacity(series.len());
    for (i, col) in series.iter().enumerate() {
        let hist = &history[i];
        let (polarity, summary) = match hist.len().checked_sub(2) {
            Some(newest) => {
                let (d_new, v_new) = &hist[newest + 1];
                let (_, v_old) = &hist[newest];
                direction_and_summary(col, *v_old, *v_new, d_new)
            }
            None => (0.0, format!("{col}: insufficient observations")),
        };
        let latest = hist
            .last()
            .map(|(d, v)| format!("{}={}", d, fmt_num(*v)))
            .unwrap_or_default();
        out.push(ParsedSignal {
            title: format!("FRED {col} latest {latest}"),
            url: source_url.to_string(),
            published_at: hist.last().map(|(d, _)| d.clone()).unwrap_or_default(),
            ticker_hints: vec![col.to_string()],
            polarity_hint: polarity,
            summary,
            payload_json: serde_json::to_string(&FredPayload {
                series: col.to_string(),
                observations: hist
                    .iter()
                    .rev()
                    .take(5)
                    .rev()
                    .map(|(d, v)| FredObs {
                        date: d.clone(),
                        value: *v,
                    })
                    .collect(),
            })?,
        });
    }
    Ok(out)
}

/// Parses a FRED numeric cell: `.` / empty -> None.
fn parse_fred_number(raw: &str) -> Option<f64> {
    let raw = raw.trim();
    if raw.is_empty() || raw == "." {
        return None;
    }
    raw.parse::<f64>().ok()
}

/// Directional polarity from the newest two observations.
fn direction_and_summary(col: &str, old: f64, new: f64, new_date: &str) -> (f64, String) {
    let delta = new - old;
    let rel = if old.abs() > f64::EPSILON {
        delta / old.abs()
    } else {
        0.0
    };
    // ±0.5 base sign plus up to ±0.5 scaled by relative change (capped 10%).
    let polarity = if delta == 0.0 {
        0.0
    } else {
        (0.5 * delta.signum() + rel * 5.0).clamp(-1.0, 1.0)
    };
    let arrow = if delta > 0.0 {
        "up"
    } else if delta < 0.0 {
        "down"
    } else {
        "flat"
    };
    (
        polarity,
        format!(
            "{col} {arrow} {:+} to {} as of {date} (prev {})",
            delta,
            fmt_num(new),
            fmt_num(old),
            date = new_date
        ),
    )
}

/// Formats a number compactly (up to 2 decimals, no trailing zeros).
fn fmt_num(v: f64) -> String {
    if (v - v.round()).abs() < f64::EPSILON {
        format!("{}", v.round() as i64)
    } else {
        format!("{v:.2}")
    }
}

/// Payload stored in `payload_json` for a FRED series.
#[derive(serde::Serialize)]
struct FredPayload {
    series: String,
    observations: Vec<FredObs>,
}

/// One (date, value) observation.
#[derive(serde::Serialize)]
struct FredObs {
    date: String,
    value: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real probe shape (`fred_csv_multi` sample, DGS2 mostly missing).
    const MULTI_CSV: &str = "\
observation_date,DGS2,DGS10
1962-01-02,,4.06
1962-01-03,,4.03
2026-11-25,3.50,4.10
2026-11-26,3.55,4.05
2026-11-27,3.60,.";

    #[test]
    fn cockpit_series_are_seven_ids_with_at_most_two_per_url() {
        assert_eq!(
            FRED_CSV_SERIES,
            [
                "DGS10",
                "DGS2",
                "FEDFUNDS",
                "CPIAUCSL",
                "PCEPI",
                "PAYEMS",
                "BAMLH0A0HYM2",
            ]
        );
        let urls = split_fred_series_urls(FRED_CSV_SERIES);
        assert_eq!(
            urls,
            vec![
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=DGS10,DGS2",
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=FEDFUNDS,CPIAUCSL",
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=PCEPI,PAYEMS",
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=BAMLH0A0HYM2",
            ]
        );
        for url in &urls {
            let series = url
                .split_once("id=")
                .expect("id query")
                .1
                .split(',')
                .filter(|part| !part.is_empty())
                .count();
            assert!(series <= MAX_SERIES_PER_REQUEST, "{url}");
        }
    }

    #[test]
    fn splits_pairs_of_two() {
        let urls = split_fred_series_urls(&["A", "B", "C", "D", "E"]);
        assert_eq!(
            urls,
            vec![
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=A,B",
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=C,D",
                "https://fred.stlouisfed.org/graph/fredgraph.csv?id=E",
            ]
        );
    }

    #[test]
    fn splits_empty_to_empty() {
        assert!(split_fred_series_urls(&[]).is_empty());
    }

    #[test]
    fn parses_multi_csv_with_missing_values() {
        let url = "https://fred.stlouisfed.org/graph/fredgraph.csv?id=DGS2,DGS10";
        let out = parse_fred_multi_csv(MULTI_CSV, url).expect("parse ok");
        assert_eq!(out.len(), 2);
        // DGS2: newest two non-missing rows 3.55 -> 3.60 (up).
        let dgs2 = &out[0];
        assert_eq!(dgs2.ticker_hints, vec!["DGS2"]);
        assert!(dgs2.polarity_hint > 0.0, "rise must be positive");
        assert_eq!(dgs2.published_at, "2026-11-27");
        assert!(dgs2.summary.contains("up"));
        // DGS10: 4.10 -> 4.05 (down), trailing "." row ignored.
        let dgs10 = &out[1];
        assert!(dgs10.polarity_hint < 0.0, "fall must be negative");
        assert_eq!(dgs10.published_at, "2026-11-26");
        // payload_json carries the last observations.
        assert!(dgs10.payload_json.contains("\"series\":\"DGS10\""));
    }

    #[test]
    fn single_series_shape() {
        let csv = "observation_date,DGS10\n1962-01-02,4.06\n1962-01-03,4.03\n";
        let out = parse_fred_multi_csv(csv, "u").expect("ok");
        assert_eq!(out.len(), 1);
        assert!(out[0].polarity_hint < 0.0);
    }

    #[test]
    fn flat_series_is_neutral() {
        let csv = "observation_date,X\n2026-01-01,5.0\n2026-01-02,5.0\n";
        let out = parse_fred_multi_csv(csv, "u").expect("ok");
        assert_eq!(out[0].polarity_hint, 0.0);
    }

    #[test]
    fn bad_header_is_error() {
        let err = parse_fred_multi_csv("date,v\n1,2\n", "u").unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    #[test]
    fn empty_csv_is_error() {
        let err = parse_fred_multi_csv("", "u").unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    #[test]
    fn single_observation_is_neutral_insufficient() {
        let csv = "observation_date,X\n2026-01-01,5.0\n";
        let out = parse_fred_multi_csv(csv, "u").expect("ok");
        assert_eq!(out[0].polarity_hint, 0.0);
        assert!(out[0].summary.contains("insufficient"));
    }
}
