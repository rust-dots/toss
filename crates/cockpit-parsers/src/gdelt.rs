//! GDELT 2.0 bulk feed parsing: `lastupdate.txt` and export CSV zips.
//!
//! `http://data.gdeltproject.org/gdeltv2/lastupdate.txt` serves three
//! whitespace-separated lines (`size md5 url`): export, mentions, gkg
//! (real probe: `rea-evidence/sumin_http_probe.evidence.json#gdelt_bulk_lastupdate`).
//! The export zip contains one 61-column TSV per 15-minute window; this
//! module extracts the columns the cockpit needs
//! (`connectors/c02_gdelt_v2_bulk.spec.json`).

use std::io::Read;

use crate::quality;
use crate::{ParseError, ParsedSignal};

/// One line of `lastupdate.txt`: byte size, md5, and download URL.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GdeltFileEntry {
    /// Byte size of the zip as advertised by the server.
    pub size_bytes: u64,
    /// MD5 hex digest of the zip.
    pub md5: String,
    /// Full download URL.
    pub url: String,
}

/// The three file entries advertised by `lastupdate.txt`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GdeltFiles {
    /// `export.CSV.zip` (event table).
    pub export: GdeltFileEntry,
    /// `mentions.CSV.zip`.
    pub mentions: GdeltFileEntry,
    /// `gkg.csv.zip` (global knowledge graph).
    pub gkg: GdeltFileEntry,
}

/// Parses the 3-line `lastupdate.txt` payload.
pub fn parse_lastupdate_txt(txt: &str) -> Result<GdeltFiles, ParseError> {
    let mut lines = txt.lines().map(str::trim).filter(|l| !l.is_empty());
    let export = parse_line(
        lines.next().ok_or_else(|| {
            ParseError::Malformed("lastupdate.txt: missing export line".to_string())
        })?,
        "export",
    )?;
    let mentions = parse_line(
        lines.next().ok_or_else(|| {
            ParseError::Malformed("lastupdate.txt: missing mentions line".to_string())
        })?,
        "mentions",
    )?;
    let gkg = parse_line(
        lines
            .next()
            .ok_or_else(|| ParseError::Malformed("lastupdate.txt: missing gkg line".to_string()))?,
        "gkg",
    )?;
    Ok(GdeltFiles {
        export,
        mentions,
        gkg,
    })
}

/// Parses one `size md5 url` line.
fn parse_line(line: &str, which: &str) -> Result<GdeltFileEntry, ParseError> {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 3 {
        return Err(ParseError::Malformed(format!(
            "lastupdate.txt {which}: expected 3 fields, got {}",
            parts.len()
        )));
    }
    let size_bytes = parts[0].parse::<u64>().map_err(|_| {
        ParseError::Malformed(format!("lastupdate.txt {which}: bad size {:?}", parts[0]))
    })?;
    Ok(GdeltFileEntry {
        size_bytes,
        md5: parts[1].to_string(),
        url: parts[2].to_string(),
    })
}

/// Extracts the first CSV entry from an export zip and parses it as a
/// 61-column TSV, emitting at most `limit` signals.
///
/// GDELT export TSV has no header row; columns are positional. The
/// extracted fields follow the GDELT 2.0 event table spec:
/// `GLOBALEVENTID`(0), `SQLDATE`(1), `Actor1Code`(6), `Actor2Code`(16),
/// `GoldsteinScale`(30), `ActionGeo_FullName`(52), `SOURCEURL`(60).
pub fn parse_gdelt_export_zip(
    zip_bytes: &[u8],
    limit: usize,
) -> Result<Vec<ParsedSignal>, ParseError> {
    let cursor = std::io::Cursor::new(zip_bytes);
    let mut archive =
        zip::ZipArchive::new(cursor).map_err(|e| ParseError::Zip(format!("open: {e}")))?;
    // Find the first .CSV entry (export zips hold exactly one).
    let mut first: Option<String> = None;
    for i in 0..archive.len() {
        let name = archive
            .by_index(i)
            .map_err(|e| ParseError::Zip(format!("entry {i}: {e}")))?
            .name()
            .to_string();
        if name.to_ascii_uppercase().ends_with(".CSV") {
            first = Some(name);
            break;
        }
    }
    let name = first.ok_or_else(|| ParseError::Zip("no .CSV entry in export zip".to_string()))?;
    let mut entry = archive
        .by_name(&name)
        .map_err(|e| ParseError::Zip(format!("read {name}: {e}")))?;
    let mut tsv = String::new();
    entry
        .read_to_string(&mut tsv)
        .map_err(|e| ParseError::Zip(format!("read_to_string {name}: {e}")))?;

    Ok(parse_export_tsv(&tsv, limit))
}

/// Parses export TSV rows into signals (public for tests).
pub fn parse_export_tsv(tsv: &str, limit: usize) -> Vec<ParsedSignal> {
    let mut out = Vec::new();
    for line in tsv.lines() {
        if out.len() >= limit {
            break;
        }
        if line.trim().is_empty() {
            continue;
        }
        let cols: Vec<&str> = line.split('\t').collect();
        if cols.len() < 61 {
            continue; // not an export row
        }
        let global_event_id = cols[0];
        let sqldate = cols[1];
        let actor1 = cols[6];
        let actor2 = cols[16];
        let goldstein = cols[30].parse::<f64>().unwrap_or(0.0);
        let avg_tone = cols[34].parse::<f64>().unwrap_or(0.0);
        let geo = cols[52];
        let source_url = cols[60];

        // Polarity: AvgTone dominates ([-10,10] -> [-0.5,0.5]); Goldstein
        // ([-10,+10] conflict/cooperation) adds up to ±0.5.
        let tone = (avg_tone / 10.0).clamp(-0.5, 0.5);
        let gold = (goldstein / 10.0).clamp(-0.5, 0.5);
        let polarity = (tone + gold).clamp(-1.0, 1.0);

        let date = iso_date(sqldate);
        let title = event_title(actor1, actor2, geo);
        let payload = GdeltEventPayload {
            global_event_id: global_event_id.to_string(),
            sqldate: sqldate.to_string(),
            actor1_code: actor1.to_string(),
            actor2_code: actor2.to_string(),
            goldstein_scale: goldstein,
            avg_tone,
            action_geo_full_name: geo.to_string(),
            source_url: source_url.to_string(),
        };
        // Quality layer over the URL slug: company/ticker names and
        // sentiment phrasing often only appear in the source URL.
        let ticker_hints = quality::extract_ticker_hints(source_url);
        let url_polarity = quality::estimate_polarity(source_url);
        // Tone/Goldstein stay dominant; the URL text adds up to ±0.3.
        let polarity = (polarity * 0.7 + url_polarity * 0.3).clamp(-1.0, 1.0);
        out.push(ParsedSignal {
            title,
            url: source_url.to_string(),
            published_at: date,
            ticker_hints,
            polarity_hint: polarity,
            summary: format!(
                "GDELT event {global_event_id}: tone {avg_tone:.1}, Goldstein {goldstein:.1}, geo {}",
                if geo.is_empty() { "-" } else { geo }
            ),
            payload_json: serde_json::to_string(&payload)
                .unwrap_or_else(|_| "{}".to_string()),
        });
    }
    out
}

/// Builds a readable title from actor codes and geography.
fn event_title(actor1: &str, actor2: &str, geo: &str) -> String {
    let a1 = if actor1.is_empty() { "?" } else { actor1 };
    let a2 = if actor2.is_empty() { "?" } else { actor2 };
    if geo.is_empty() {
        format!("GDELT: {a1} - {a2}")
    } else {
        format!("GDELT: {a1} - {a2} @ {geo}")
    }
}

/// `YYYYMMDD` -> `YYYY-MM-DD` (passthrough when not 8 digits).
fn iso_date(sqldate: &str) -> String {
    if sqldate.len() == 8 && sqldate.chars().all(|c| c.is_ascii_digit()) {
        format!("{}-{}-{}", &sqldate[..4], &sqldate[4..6], &sqldate[6..8])
    } else {
        sqldate.to_string()
    }
}

/// Payload stored in `payload_json` for one GDELT event.
#[derive(serde::Serialize)]
struct GdeltEventPayload {
    global_event_id: String,
    sqldate: String,
    actor1_code: String,
    actor2_code: String,
    goldstein_scale: f64,
    avg_tone: f64,
    action_geo_full_name: String,
    source_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Real probe sample (`gdelt_bulk_lastupdate`, 2026-11-27 12:00 window).
    const LASTUPDATE: &str = "\
42203 86dfbc474a1cc5b08c2cf8dbb00eb716 http://data.gdeltproject.org/gdeltv2/20261127120000.export.CSV.zip
58673 562103f49b11b73002c41ad5ac7367aa http://data.gdeltproject.org/gdeltv2/20261127120000.mentions.CSV.zip
3882274 d97ed2fa97f088705c4055c7133903ef http://data.gdeltproject.org/gdeltv2/20261127120000.gkg.csv.zip";

    #[test]
    fn parses_three_lines() {
        let files = parse_lastupdate_txt(LASTUPDATE).expect("ok");
        assert_eq!(files.export.size_bytes, 42203);
        assert_eq!(files.export.md5, "86dfbc474a1cc5b08c2cf8dbb00eb716");
        assert!(files.export.url.ends_with("20261127120000.export.CSV.zip"));
        assert!(files
            .mentions
            .url
            .ends_with("20261127120000.mentions.CSV.zip"));
        assert_eq!(files.gkg.size_bytes, 3882274);
        assert!(files.gkg.url.ends_with("20261127120000.gkg.csv.zip"));
    }

    #[test]
    fn rejects_missing_lines() {
        let err = parse_lastupdate_txt("1 a b").unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    #[test]
    fn rejects_bad_size() {
        let err = parse_lastupdate_txt("x a b\n1 a b\n1 a b").unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    #[test]
    fn rejects_short_line() {
        let err = parse_lastupdate_txt("42203 md5only\n1 a b\n1 a b").unwrap_err();
        assert!(matches!(err, ParseError::Malformed(_)));
    }

    /// Minimal 61-column export row (columns 0..=60). Key columns are
    /// passed as `(index, value)` pairs to keep the helper short.
    fn export_row(id: &str, url: &str, cells: &[(usize, &str)]) -> String {
        let mut cols: Vec<String> = (0..61).map(|i| format!("c{i}")).collect();
        cols[0] = id.to_string();
        for (idx, value) in cells {
            cols[*idx] = value.to_string();
        }
        cols[60] = url.to_string();
        cols.join("\t")
    }

    #[test]
    fn parses_export_tsv_rows() {
        let row1 = export_row(
            "1234567890",
            "http://example.com/a",
            &[
                (1, "20261127"),
                (6, "USA"),
                (16, "CHN"),
                (30, "5.0"),
                (34, "-2.0"),
                (52, "Beijing, China"),
            ],
        );
        let row2 = export_row(
            "1234567891",
            "http://example.com/b",
            &[(1, "20261126"), (30, "-7.0"), (34, "-6.0")],
        );
        let tsv = format!("{row1}\n{row2}\n");
        let out = parse_export_tsv(&tsv, 10);
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "GDELT: USA - CHN @ Beijing, China");
        assert_eq!(out[0].published_at, "2026-11-27");
        assert_eq!(out[0].url, "http://example.com/a");
        // tone -2/10=-0.2, goldstein 5/10=0.5 -> 0.3; URL adds no signal
        // so the blended polarity is 0.3*0.7 = 0.21.
        assert!((out[0].polarity_hint - 0.21).abs() < 1e-9);
        // negative event clamps to -1.0 -> -0.7 after the URL blend.
        assert!((out[1].polarity_hint - (-0.7)).abs() < 1e-9);
        // row2 leaves actor columns as the c16 filler (no actor codes set)
        assert!(out[1].payload_json.contains("\"actor1_code\":\"c6\""));
        assert!(out[1].payload_json.contains("\"actor2_code\":\"c16\""));
    }

    #[test]
    fn limit_is_respected_and_short_rows_skipped() {
        let short = "just\tthree\tcols\n";
        let row = export_row("1", "u", &[(1, "20261127"), (6, "A"), (16, "B")]);
        let tsv = format!("{short}{row}\n{row}\n");
        let out = parse_export_tsv(&tsv, 1);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn iso_date_passthrough() {
        assert_eq!(iso_date("20261127"), "2026-11-27");
        assert_eq!(iso_date("n/a"), "n/a");
    }
}
