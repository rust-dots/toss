//! Static cell/ticker catalog: the 100-cell grid and the KOSPI common
//! blue-chip universe (`config/kospi_blue_chips.json`).
//!
//! Sources: `config/cell_catalog.json` and `config/ticker_cell_map.json`
//! (Phase 0 registry, design doc v2.0 §1.3/§2/§3/§4/§5). The JSON files are
//! embedded at compile time for [`Catalog::default_embedded`]; the same
//! schema can also be loaded from a config directory at runtime via
//! [`Catalog::load_from_dir`].
//!
//! This module is **read-only metadata**: keyword matching, polarity
//! estimation and ticker lookups. It never places orders.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// Embedded `config/cell_catalog.json` (compile-time include).
const CELL_CATALOG_JSON: &str = include_str!("../../../config/cell_catalog.json");
/// Embedded `config/ticker_cell_map.json` (compile-time include).
const TICKER_CELL_MAP_JSON: &str = include_str!("../../../config/ticker_cell_map.json");
/// Embedded KOSPI common-stock allowlist.
const KOSPI_BLUE_CHIPS_JSON: &str = include_str!("../../../config/kospi_blue_chips.json");

/// Hard cap on recommendation lists (`GET /api/picks`, sector lead picks, flow).
pub const MAX_RECOMMENDATIONS: usize = 2;

/// Errors from catalog loading/parsing.
#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    /// A config file could not be read.
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    /// A config file could not be parsed.
    #[error("json in {file}: {source}")]
    Json {
        /// Which file failed (`cell_catalog.json` / `ticker_cell_map.json`).
        file: &'static str,
        /// Parse error.
        source: serde_json::Error,
    },
}

/// Polarity keyword lists for one cell (design doc §1.3).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PolarityRule {
    /// Keywords/phrases that read bullish for this cell.
    #[serde(default)]
    pub bullish: Vec<String>,
    /// Keywords/phrases that read bearish for this cell.
    #[serde(default)]
    pub bearish: Vec<String>,
}

/// Metadata for one heatmap cell (`C01-01`..`C10-10`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CellMeta {
    /// Cell id `C01-01`..`C10-10`.
    pub cell_id: String,
    /// Parent window `C01`..`C10`.
    pub window_id: String,
    /// Grid row inside the window (0 = top, 1 = bottom).
    pub row_idx: i64,
    /// Grid column inside the window (0..=4).
    pub col_idx: i64,
    /// Korean display title.
    pub title_ko: String,
    /// Korean keywords for text matching.
    #[serde(default)]
    pub keywords_ko: Vec<String>,
    /// English keywords for text matching (case-insensitive).
    #[serde(default)]
    pub keywords_en: Vec<String>,
    /// Bullish/bearish keyword rule.
    pub polarity_rule: PolarityRule,
    /// True for the two MINE-shield cells (`C09-06`/`C09-07`): any hit is an
    /// adverse (dilution/audit) signal and blocks BUY recommendations.
    #[serde(default)]
    pub is_mine_shield: bool,
}

impl CellMeta {
    /// True when any Korean/English keyword of this cell appears in
    /// `lower_text` (already lowercased by the caller).
    ///
    /// Short keywords use a boundary so they do not fire inside a longer
    /// word: `전환` skips `전환사채`/`교환사채`, `은` and `계약` need a
    /// Hangul word break, and `IP` does not match inside `ship`.
    fn matches_text(&self, lower_text: &str) -> bool {
        self.keywords_ko
            .iter()
            .chain(self.keywords_en.iter())
            .any(|k| keyword_matches(k, lower_text))
    }
}

/// Metadata for one KOSPI common blue chip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TickerMeta {
    /// 6-digit KRX code (e.g. `005930`).
    pub ticker: String,
    /// Korean company name.
    pub name_ko: String,
    /// Always `"EQUITY"`. ETF rows are not loaded.
    pub kind: String,
    /// Primary sector window (`C01`..`C10`).
    pub sector_window: String,
    /// Cells whose positive news is bullish for this ticker.
    #[serde(default)]
    pub bullish_cells: Vec<String>,
    /// Cells to watch for risk (feeds `set_focus_tickers`).
    #[serde(default)]
    pub risk_cells: Vec<String>,
    /// DART 8-digit corp code hint (`None` for unlisted ETFs).
    pub dart_corp_code_hint: Option<String>,
}

/// The static catalog: 100 cells + the KOSPI common blue-chip book.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    cells: Vec<CellMeta>,
    tickers: Vec<TickerMeta>,
}

/// Raw JSON schema of `config/cell_catalog.json` (only the fields we need).
#[derive(Debug, Deserialize)]
struct CellCatalogFile {
    #[serde(default)]
    cells: Vec<RawCell>,
}

#[derive(Debug, Deserialize)]
struct RawCell {
    cell_id: String,
    window_id: String,
    #[serde(default)]
    row: i64,
    #[serde(default)]
    col: i64,
    title_ko: String,
    #[serde(default)]
    keywords_ko: Vec<String>,
    #[serde(default)]
    keywords_en: Vec<String>,
    polarity_rule: PolarityRule,
    #[serde(default)]
    is_mine_shield: bool,
}

/// Raw JSON schema of `config/ticker_cell_map.json` (only the fields we need).
#[derive(Debug, Deserialize)]
struct TickerMapFile {
    #[serde(default)]
    equities: Vec<RawTicker>,
    #[serde(default)]
    etfs_zero_commission_seed: Vec<RawTicker>,
}

#[derive(Debug, Deserialize)]
struct RawTicker {
    ticker: String,
    name_ko: String,
    #[serde(default)]
    sector_window: String,
    #[serde(default)]
    bullish_cells: Vec<String>,
    #[serde(default)]
    risk_cells: Vec<String>,
    dart_corp_code_hint: Option<String>,
}

impl Catalog {
    /// Loads both config files from `config_dir`
    /// (`cell_catalog.json` + `ticker_cell_map.json`).
    pub fn load_from_dir(config_dir: &Path) -> Result<Self, CatalogError> {
        let cell_path = config_dir.join("cell_catalog.json");
        let ticker_path = config_dir.join("ticker_cell_map.json");
        let cell_json = std::fs::read_to_string(&cell_path)?;
        let ticker_json = std::fs::read_to_string(&ticker_path)?;
        Self::from_json(&cell_json, &ticker_json)
    }

    /// Parses the catalog from in-memory JSON texts.
    pub fn from_json(cell_json: &str, ticker_json: &str) -> Result<Self, CatalogError> {
        let cell_file: CellCatalogFile =
            serde_json::from_str(cell_json).map_err(|source| CatalogError::Json {
                file: "cell_catalog.json",
                source,
            })?;
        let ticker_file: TickerMapFile =
            serde_json::from_str(ticker_json).map_err(|source| CatalogError::Json {
                file: "ticker_cell_map.json",
                source,
            })?;

        let mut cells: Vec<CellMeta> = cell_file
            .cells
            .into_iter()
            .map(|c| CellMeta {
                cell_id: c.cell_id,
                window_id: c.window_id,
                row_idx: c.row,
                col_idx: c.col,
                title_ko: c.title_ko,
                keywords_ko: c.keywords_ko,
                keywords_en: c.keywords_en,
                polarity_rule: c.polarity_rule,
                is_mine_shield: c.is_mine_shield,
            })
            .collect();
        cells.sort_by(|a, b| a.cell_id.cmp(&b.cell_id));

        // `etfs_zero_commission_seed` is ignored. The book is common stock only.
        let _ = ticker_file.etfs_zero_commission_seed;
        let mut tickers: Vec<TickerMeta> = ticker_file
            .equities
            .into_iter()
            .map(|t| TickerMeta {
                ticker: t.ticker,
                name_ko: t.name_ko,
                kind: "EQUITY".to_string(),
                sector_window: t.sector_window,
                bullish_cells: t.bullish_cells,
                risk_cells: t.risk_cells,
                dart_corp_code_hint: t.dart_corp_code_hint,
            })
            .collect();
        tickers.sort_by(|a, b| a.ticker.cmp(&b.ticker));

        Ok(Self { cells, tickers })
    }

    /// The embedded Phase 0 registry (compiled-in copies of the two config
    /// files). Panics only if the embedded JSON is malformed, which the test
    /// suite guards.
    pub fn default_embedded() -> Self {
        Self::from_json(CELL_CATALOG_JSON, TICKER_CELL_MAP_JSON)
            .expect("embedded catalog JSON is valid")
    }

    /// Metadata for one cell.
    pub fn cell_meta(&self, cell_id: &str) -> Option<&CellMeta> {
        self.cells.iter().find(|c| c.cell_id == cell_id)
    }

    /// All 100 cells, ordered by cell id.
    pub fn all_cells(&self) -> &[CellMeta] {
        &self.cells
    }

    /// Metadata for one ticker.
    ///
    /// Accepts the canonical 6-digit code and the common feed spellings
    /// `KRX-005930`, `A005930`, `005930.KS`, `005930.KQ`. Legacy aliases
    /// resolve to the canonical listing: SK Telecom `032350` to `017670`
    /// and Hyundai Rotem `051630` to `064350`. `051900` is LG생활건강.
    pub fn lookup_ticker(&self, ticker: &str) -> Option<&TickerMeta> {
        let key = normalize_ticker_code(ticker);
        self.tickers.iter().find(|t| t.ticker == key)
    }

    /// KOSPI common blue chips, ordered by ticker code.
    pub fn all_tickers(&self) -> &[TickerMeta] {
        &self.tickers
    }

    /// Matches heatmap cells for a news text: cells whose (Korean/English)
    /// keywords appear in `text` win; when nothing matches, falls back to
    /// `default_cells` (e.g. the connector's category cells).
    pub fn match_cells_for_text(&self, default_cells: &[String], text: &str) -> Vec<String> {
        let lower = text.to_lowercase();
        let matched: Vec<String> = self
            .cells
            .iter()
            .filter(|c| c.matches_text(&lower))
            .map(|c| c.cell_id.clone())
            .collect();
        if matched.is_empty() {
            self.fallback_default_cells(default_cells)
        } else {
            matched
        }
    }

    /// Drops MINE-shield defaults unless every default cell is a mine shield.
    fn fallback_default_cells(&self, default_cells: &[String]) -> Vec<String> {
        let all_mine = !default_cells.is_empty()
            && default_cells
                .iter()
                .all(|id| self.cell_meta(id).is_some_and(|meta| meta.is_mine_shield));
        if all_mine {
            return default_cells.to_vec();
        }
        default_cells
            .iter()
            .filter(|id| !self.cell_meta(id).is_some_and(|meta| meta.is_mine_shield))
            .cloned()
            .collect()
    }

    /// Estimates the polarity of `text` as read through `cell_id`, in
    /// `-1.0..=1.0` (bullish/bearish keyword rule).
    ///
    /// No rule hit → `0.0`; otherwise `(bull_hits - bear_hits) / total`.
    /// For MINE-shield cells (`C09-06`/`C09-07`) any match is adverse:
    /// the result is forced negative (dilution / audit opinion block).
    pub fn estimate_polarity(&self, cell_id: &str, text: &str) -> f64 {
        let Some(cell) = self.cell_meta(cell_id) else {
            return 0.0;
        };
        let lower = text.to_lowercase();
        let bull = count_hits(&cell.polarity_rule.bullish, &lower);
        let bear = count_hits(&cell.polarity_rule.bearish, &lower);
        let base = if bull + bear == 0 {
            0.0
        } else {
            (bull as f64 - bear as f64) / (bull + bear) as f64
        };
        if cell.is_mine_shield {
            let cell_hit = cell.matches_text(&lower);
            if !cell_hit && bull + bear == 0 {
                return 0.0;
            }
            return if base < 0.0 { base } else { -1.0 };
        }
        base
    }
}

/// Counts rule keywords contained in `lower_text`.
fn count_hits(keywords: &[String], lower_text: &str) -> usize {
    keywords
        .iter()
        .filter(|k| keyword_matches(k, lower_text))
        .count()
}

/// Canonical 6-digit KRX code for a feed ticker spelling.
pub fn normalize_ticker_code(raw: &str) -> String {
    let s = raw.trim();
    let s = s
        .strip_prefix("KRX-")
        .or_else(|| s.strip_prefix("krx-"))
        .unwrap_or(s);
    let s = strip_leading_a(s);
    let s = strip_market_suffix(s);
    match s {
        "032350" => "017670".to_string(),
        "051630" => "064350".to_string(),
        other => other.to_string(),
    }
}

/// `A005930` / `a005930` is the legacy alpha-prefixed short code.
fn strip_leading_a(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix('A').or_else(|| s.strip_prefix('a')) {
        if is_six_digits(rest) {
            return rest;
        }
    }
    s
}

/// `005930.KS` / `005930.KQ` (and lowercase) drop the venue suffix.
fn strip_market_suffix(s: &str) -> &str {
    for suffix in [".KS", ".ks", ".KQ", ".kq"] {
        if let Some(rest) = s.strip_suffix(suffix) {
            if is_six_digits(rest) {
                return rest;
            }
        }
    }
    s
}

fn is_six_digits(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| b.is_ascii_digit())
}

/// Keyword hit with the short-token guards described on [`CellMeta::matches_text`].
fn keyword_matches(keyword: &str, lower_text: &str) -> bool {
    let kw = keyword.to_lowercase();
    match kw.as_str() {
        "전환" => contains_jeonhwan_not_bond(lower_text),
        "은" => hangul_bounded(lower_text, "은"),
        "ip" => ascii_word_bounded(lower_text, "ip"),
        "계약" => hangul_bounded(lower_text, "계약"),
        _ => {
            let ascii_edge = kw.chars().next().is_some_and(|c| c.is_ascii_alphanumeric())
                || kw
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric());
            if !ascii_edge {
                return lower_text.contains(&kw);
            }
            if ascii_edge_bounded(lower_text, &kw) {
                return true;
            }
            // "EV 판매" still hits "EV판매": Hangul is not an ASCII edge.
            kw.contains(char::is_whitespace) && phrase_with_optional_space(lower_text, &kw)
        }
    }
}

/// True when `kw` occurs without an ASCII alphanumeric neighbor on an
/// alphanumeric edge. Hangul neighbors still match (`EV판매`, `HBM은`, `CB발행`).
pub fn ascii_edge_bounded(lower_text: &str, kw: &str) -> bool {
    if kw.is_empty() {
        return false;
    }
    let check_before = kw.chars().next().is_some_and(|c| c.is_ascii_alphanumeric());
    let check_after = kw
        .chars()
        .next_back()
        .is_some_and(|c| c.is_ascii_alphanumeric());
    let mut start = 0usize;
    while let Some(pos) = lower_text[start..].find(kw) {
        let abs = start + pos;
        let end = abs + kw.len();
        if token_edges_ok(lower_text, abs, end, check_before, check_after) {
            return true;
        }
        start = end;
    }
    false
}

fn token_edges_ok(
    text: &str,
    abs: usize,
    end: usize,
    check_before: bool,
    check_after: bool,
) -> bool {
    let before_ok = !check_before
        || text[..abs]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
    let after_ok = !check_after
        || text[end..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
    before_ok && after_ok
}

/// Multi-word keyword with optional spaces so `EV 판매` hits `EV판매`.
fn phrase_with_optional_space(text: &str, kw: &str) -> bool {
    let parts: Vec<&str> = kw.split_whitespace().collect();
    if parts.len() < 2 {
        return false;
    }
    let first = parts[0];
    let mut start = 0usize;
    while start < text.len() {
        let Some(pos) = text[start..].find(first) else {
            return false;
        };
        let abs = start + pos;
        let end = abs + first.len();
        let check_before = first
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let check_after = first
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        if token_edges_ok(text, abs, end, check_before, check_after)
            && rest_follows(text, end, &parts[1..])
        {
            return true;
        }
        start = end;
    }
    false
}

fn rest_follows(text: &str, mut at: usize, rest: &[&str]) -> bool {
    for part in rest {
        let tail = &text[at..];
        let skipped = tail.len() - tail.trim_start_matches(char::is_whitespace).len();
        at += skipped;
        if !text[at..].starts_with(part) {
            return false;
        }
        let end = at + part.len();
        let check_before = part
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        let check_after = part
            .chars()
            .next_back()
            .is_some_and(|c| c.is_ascii_alphanumeric());
        if !token_edges_ok(text, at, end, check_before, check_after) {
            return false;
        }
        at = end;
    }
    true
}

/// General market and disclosure feeds that may light cells outside one sector.
pub fn is_cross_sector_site(site_id: &str) -> bool {
    matches!(
        site_id,
        "c09_opendart_list"
            | "c09_einfomax_rss"
            | "c09_hankyung_rss"
            | "c09_mk_rss"
            | "c09_edaily_rss"
            | "c09_naver_news_api"
            | "c01_investing_kr_rss"
            | "c01_fed_press"
            | "c01_ecb_rss"
            | "c01_boj_rss"
            | "c02_bis_rss"
            | "c02_naver_news_gov"
            | "c03_sec_edgar"
            | "c03_sec_8k_atom"
    )
}

/// Routes one headline to cells using keyword edges and the site's sector.
pub fn route_text_to_cells(
    catalog: &Catalog,
    site_id: &str,
    category: &str,
    default_cells: &[String],
    text: &str,
    ticker_hints: &[String],
    polarity_hint: f64,
) -> Vec<String> {
    let matched = catalog.match_cells_for_text(default_cells, text);
    let mut cell_strs = if is_cross_sector_site(site_id) {
        matched
    } else {
        scope_sector_cells(catalog, category, default_cells, matched)
    };
    let drop_mines = site_id.starts_with("c07_");
    for hint in ticker_hints {
        let Some(meta) = catalog.lookup_ticker(hint) else {
            continue;
        };
        let extra = if polarity_hint < -0.15 {
            &meta.risk_cells
        } else {
            &meta.bullish_cells
        };
        for cell in extra {
            if drop_mines
                && catalog
                    .cell_meta(cell)
                    .is_some_and(|meta| meta.is_mine_shield)
            {
                continue;
            }
            if !cell_strs.iter().any(|existing| existing == cell) {
                cell_strs.push(cell.clone());
            }
        }
    }
    if site_id.starts_with("c07_") {
        cell_strs.retain(|cell| cell.starts_with("C07-"));
    }
    cell_strs
}

fn scope_sector_cells(
    catalog: &Catalog,
    category: &str,
    default_cells: &[String],
    matched: Vec<String>,
) -> Vec<String> {
    let filtered: Vec<String> = matched
        .into_iter()
        .filter(|cell| {
            (cell.starts_with(category) || default_cells.iter().any(|id| id == cell))
                && !catalog
                    .cell_meta(cell)
                    .is_some_and(|meta| meta.is_mine_shield)
        })
        .collect();
    if !filtered.is_empty() {
        return filtered;
    }
    default_cells
        .iter()
        .filter(|cell| {
            !catalog
                .cell_meta(cell)
                .is_some_and(|meta| meta.is_mine_shield)
        })
        .cloned()
        .collect()
}

/// `전환` matches a turnaround word, not the bond compounds `전환사채` /
/// `교환사채` (the latter does not contain `전환` at all).
fn contains_jeonhwan_not_bond(text: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = text[start..].find("전환") {
        let abs = start + pos;
        let end = abs + "전환".len();
        if !text[end..].starts_with("사채") {
            return true;
        }
        start = end;
    }
    false
}

fn is_hangul_syllable(c: char) -> bool {
    ('\u{AC00}'..='\u{D7A3}').contains(&c)
}

/// True when `keyword` occurs with a non-Hangul neighbor on both sides.
fn hangul_bounded(text: &str, keyword: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = text[start..].find(keyword) {
        let abs = start + pos;
        let end = abs + keyword.len();
        let before_ok = text[..abs]
            .chars()
            .next_back()
            .map_or(true, |c| !is_hangul_syllable(c));
        let after_ok = text[end..]
            .chars()
            .next()
            .map_or(true, |c| !is_hangul_syllable(c));
        if before_ok && after_ok {
            return true;
        }
        start = end;
    }
    false
}

/// ASCII word boundary: neighbors must not extend an alphanumeric token.
fn ascii_word_bounded(lower_text: &str, word: &str) -> bool {
    let mut start = 0usize;
    while let Some(pos) = lower_text[start..].find(word) {
        let abs = start + pos;
        let end = abs + word.len();
        let before_ok = lower_text[..abs]
            .chars()
            .next_back()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
        let after_ok = lower_text[end..]
            .chars()
            .next()
            .map_or(true, |c| !c.is_ascii_alphanumeric());
        if before_ok && after_ok {
            return true;
        }
        start = abs + 1;
    }
    false
}

/// Why a name is outside the KOSPI common blue-chip book.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlueChipReject {
    /// 6-digit code is not in `config/kospi_blue_chips.json`.
    NotInCatalog,
    /// Market is not `KOSPI`.
    MarketNotKospi,
    /// `ETF` / `EF`.
    Etf,
    /// `ETN`.
    Etn,
    /// Overseas listed fund.
    ForeignEtf,
    /// Leverage factor other than 1.
    LeveragedOrInverse,
    /// Preferred share.
    Preferred,
    /// SPAC listing.
    Spac,
    /// Trading halt.
    Suspended,
    /// Mine shield blocks a new buy.
    MineBlocked,
}

/// Inputs for [`is_kospi_blue_chip_eligible`].
pub struct StockEligibilityInput<'a> {
    /// 6-digit code or a feed spelling accepted by [`normalize_ticker_code`].
    pub ticker: &'a str,
    /// Display name. Empty skips the brand scan.
    pub name_ko: &'a str,
    /// Toss market (`KOSPI`, `KOSDAQ`, `NYSE`, ...).
    pub market: &'a str,
    /// `STOCK` / `EQ` / `ETF` / `ETN` / `FOREIGN_ETF`.
    pub security_type: &'a str,
    /// `None` or `1.0` is a common stock. `2.0` / `-1.0` / `-2.0` are rejected.
    pub leverage_factor: Option<f64>,
    /// `Some(false)` is a preferred share.
    pub is_common_share: Option<bool>,
    /// SPAC flag.
    pub is_spac: bool,
    /// Trading halt.
    pub is_suspended: bool,
    /// Buy-ranking mine block. Sell of a holding passes `false`.
    pub mine_blocked: bool,
}

/// Allowlisted 6-digit codes from the embedded blue-chip file.
fn blue_chip_codes() -> &'static std::collections::HashSet<String> {
    use std::sync::OnceLock;
    static SET: OnceLock<std::collections::HashSet<String>> = OnceLock::new();
    SET.get_or_init(|| {
        let value: serde_json::Value =
            serde_json::from_str(KOSPI_BLUE_CHIPS_JSON).expect("blue chip catalog JSON");
        value["names"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|row| {
                row.get("ticker")
                    .and_then(|v| v.as_str())
                    .map(str::to_string)
            })
            .collect()
    })
}

fn name_is_preferred(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.ends_with("우B") || trimmed.ends_with("우C") || trimmed.ends_with('우')
}

fn name_has_banned_brand(name: &str) -> bool {
    const BRANDS: &[&str] = &[
        "KODEX",
        "TIGER",
        "KBSTAR",
        "ARIRANG",
        "ACE",
        "SOL",
        "PLUS",
        "KOSEF",
        "HANARO",
        "TIMEFOLIO",
        "레버리지",
        "인버스",
        "스팩",
        "ETN",
    ];
    let upper = name.to_uppercase();
    BRANDS
        .iter()
        .any(|brand| upper.contains(&brand.to_uppercase()))
}

/// Returns `Ok(())` when `stock` may be recommended or bought.
///
/// A sell of an existing holding skips rule 8 by passing `mine_blocked: false`
/// and is decided by the caller when this returns `Err` for a non-mine reason.
pub fn is_kospi_blue_chip_eligible(stock: &StockEligibilityInput) -> Result<(), BlueChipReject> {
    if stock.is_suspended {
        return Err(BlueChipReject::Suspended);
    }
    if stock.is_spac {
        return Err(BlueChipReject::Spac);
    }
    let code = normalize_ticker_code(stock.ticker);
    if !blue_chip_codes().contains(&code) {
        return Err(BlueChipReject::NotInCatalog);
    }
    if !stock.market.trim().eq_ignore_ascii_case("KOSPI") {
        return Err(BlueChipReject::MarketNotKospi);
    }
    match stock.security_type.trim().to_ascii_uppercase().as_str() {
        "STOCK" | "EQ" => {}
        "ETF" | "EF" => return Err(BlueChipReject::Etf),
        "ETN" => return Err(BlueChipReject::Etn),
        "FOREIGN_ETF" => return Err(BlueChipReject::ForeignEtf),
        _ => return Err(BlueChipReject::Etf),
    }
    if let Some(factor) = stock.leverage_factor {
        if !factor.is_finite() || (factor - 1.0).abs() > 1e-9 {
            return Err(BlueChipReject::LeveragedOrInverse);
        }
    }
    if stock.is_common_share == Some(false) || name_is_preferred(stock.name_ko) {
        return Err(BlueChipReject::Preferred);
    }
    if name_has_banned_brand(stock.name_ko) {
        return Err(BlueChipReject::Etf);
    }
    if stock.mine_blocked {
        return Err(BlueChipReject::MineBlocked);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn catalog() -> Catalog {
        Catalog::default_embedded()
    }

    #[test]
    fn embedded_catalog_has_100_cells_and_blue_chips() {
        let cat = catalog();
        assert_eq!(cat.all_cells().len(), 100);
        assert_eq!(cat.all_tickers().len(), 69);
        assert!(cat.all_tickers().iter().all(|t| t.kind == "EQUITY"));
        assert!(cat.lookup_ticker("091160").is_none());
        assert!(cat.lookup_ticker("247540").is_none());
        assert!(cat.lookup_ticker("005935").is_none());
    }

    #[test]
    fn cell_meta_lookup_and_shield_cells() {
        let cat = catalog();
        let cell = cat.cell_meta("C09-06").expect("C09-06 exists");
        assert_eq!(cell.window_id, "C09");
        assert!(cell.is_mine_shield);
        assert!(cat.cell_meta("C09-07").unwrap().is_mine_shield);
        assert!(!cat.cell_meta("C01-01").unwrap().is_mine_shield);
        assert!(cat.cell_meta("C11-01").is_none());
        // Every cell id is unique and well-formed.
        let ids: Vec<&str> = cat.all_cells().iter().map(|c| c.cell_id.as_str()).collect();
        assert_eq!(ids.len(), 100);
        assert_eq!(cat.all_cells()[0].cell_id, "C01-01");
        assert_eq!(cat.all_cells()[99].cell_id, "C10-10");
    }

    #[test]
    fn ticker_lookup_equity_and_new_blue_chip() {
        let cat = catalog();
        let samsung = cat.lookup_ticker("005930").expect("samsung");
        assert_eq!(samsung.name_ko, "삼성전자");
        assert_eq!(samsung.kind, "EQUITY");
        assert_eq!(samsung.sector_window, "C03");
        assert_eq!(samsung.dart_corp_code_hint.as_deref(), Some("00126380"));
        assert!(samsung.risk_cells.contains(&"C09-08".to_string()));

        let kepco = cat.lookup_ticker("015760").expect("kepco");
        assert_eq!(kepco.name_ko, "한국전력");
        assert_eq!(kepco.kind, "EQUITY");
        assert_eq!(kepco.sector_window, "C01");
        assert!(kepco.risk_cells.iter().any(|c| c == "C09-06"));
        assert!(cat.lookup_ticker("999999").is_none());
    }

    #[test]
    fn match_cells_for_text_keyword_hit_and_fallback() {
        let cat = catalog();
        // "연준"/"기준금리" are C01 rate-cell keywords in the registry.
        let hit = cat.match_cells_for_text(&[], "연준이 기준금리를 인하했다");
        assert!(!hit.is_empty());
        assert!(hit.iter().all(|id| id.starts_with("C01")));
        // English keywords match case-insensitively.
        let en = cat.match_cells_for_text(&[], "FED FUNDS rate cut expected");
        assert!(en.iter().any(|id| id == "C01-01"));
        // No keyword anywhere → fall back to the connector default cells.
        let defaults = vec!["C07-01".to_string(), "C07-02".to_string()];
        let fallback = cat.match_cells_for_text(&defaults, "무관한 이야기");
        assert_eq!(fallback, defaults);
    }

    #[test]
    fn estimate_polarity_bullish_bearish_and_shield() {
        let cat = catalog();
        // Bullish rule phrase on the C01-01 macro cell.
        let bull = cat.estimate_polarity("C01-01", "FOMC 이후 금리동결·인하 기대 상승");
        assert!(bull > 0.0, "bullish got {bull}");
        // Bearish rule phrase on the same cell.
        let bear = cat.estimate_polarity("C01-01", "인플레 재가속 경고가 나왔다");
        assert!(bear < 0.0, "bearish got {bear}");
        // No rule hit → neutral.
        assert_eq!(cat.estimate_polarity("C01-01", "무관한 이야기"), 0.0);
        // Unknown cell → neutral.
        assert_eq!(cat.estimate_polarity("C11-01", "금리 인하"), 0.0);
        // MINE-shield cells are hard-negative on any keyword match.
        let shield = cat.estimate_polarity("C09-06", "유상증자 물량이 쏟아진다");
        assert!(shield < 0.0, "shield got {shield}");
        // Unmatched text on a shield cell stays neutral.
        assert_eq!(cat.estimate_polarity("C09-06", "무관한 이야기"), 0.0);
    }

    #[test]
    fn load_from_dir_matches_embedded() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../config");
        let from_dir = Catalog::load_from_dir(&dir).expect("config dir loads");
        assert_eq!(from_dir, catalog());
        // Missing directory surfaces as an io error.
        let err = Catalog::load_from_dir(Path::new("Z:/definitely/missing/dir"));
        assert!(matches!(err, Err(CatalogError::Io(_))));
    }

    #[test]
    fn ticker_normalization_strips_venue_prefixes_and_legacy_alias() {
        let cat = catalog();
        for raw in [
            "KRX-005930",
            "A005930",
            "005930.KS",
            "005930.KQ",
            "krx-005930",
        ] {
            let hit = cat.lookup_ticker(raw).expect(raw);
            assert_eq!(hit.ticker, "005930", "{raw}");
        }
        let sk = cat.lookup_ticker("032350").expect("legacy sk telecom");
        assert_eq!(sk.ticker, "017670");
        assert_eq!(sk.name_ko, "SK텔레콤");
        assert_eq!(cat.lookup_ticker("017670").unwrap().ticker, "017670");
        assert_eq!(cat.lookup_ticker("KRX-032350").unwrap().ticker, "017670");

        let rotem = cat.lookup_ticker("051630").expect("legacy hyundai rotem");
        assert_eq!(rotem.ticker, "064350");
        assert_eq!(rotem.name_ko, "현대로템");
        assert_eq!(cat.lookup_ticker("064350").unwrap().ticker, "064350");
        assert_eq!(cat.lookup_ticker("KRX-051630").unwrap().ticker, "064350");
        assert_eq!(cat.lookup_ticker("051630.KS").unwrap().ticker, "064350");

        let lg_hh = cat.lookup_ticker("051900").expect("lg household");
        assert_eq!(lg_hh.ticker, "051900");
        assert_eq!(lg_hh.name_ko, "LG생활건강");
        assert_eq!(cat.lookup_ticker("006260").unwrap().ticker, "006260");
        assert_eq!(cat.lookup_ticker("006260").unwrap().name_ko, "LS");
        assert_eq!(cat.lookup_ticker("A051900").unwrap().ticker, "051900");

        assert_eq!(normalize_ticker_code("032350"), "017670");
        assert_eq!(normalize_ticker_code("051630"), "064350");
        assert_eq!(normalize_ticker_code("051900"), "051900");
        assert!(cat
            .all_tickers()
            .iter()
            .all(|t| { t.ticker != "032350" && t.ticker != "051630" }));
    }

    #[test]
    fn every_equity_watches_both_mine_cells() {
        let cat = catalog();
        let equities: Vec<_> = cat
            .all_tickers()
            .iter()
            .filter(|t| t.kind == "EQUITY")
            .collect();
        assert_eq!(equities.len(), 69);
        for ticker in equities {
            assert!(
                ticker.risk_cells.iter().any(|c| c == "C09-06"),
                "{} missing C09-06",
                ticker.ticker
            );
            assert!(
                ticker.risk_cells.iter().any(|c| c == "C09-07"),
                "{} missing C09-07",
                ticker.ticker
            );
        }
    }

    #[test]
    fn short_keywords_do_not_partial_match() {
        let cat = catalog();
        let bonds = cat.match_cells_for_text(&[], "XX전자 전환사채 및 교환사채 발행");
        assert!(bonds.iter().any(|id| id == "C09-06"), "{bonds:?}");
        assert!(
            !bonds.iter().any(|id| id == "C10-03"),
            "전환 must not fire inside 전환사채: {bonds:?}"
        );
        let turn = cat.match_cells_for_text(&[], "외국인 순매수 전환");
        assert!(turn.iter().any(|id| id == "C10-03"), "{turn:?}");

        let silver_false = cat.match_cells_for_text(&[], "오늘은 은행이 문을 연다");
        assert!(
            !silver_false.iter().any(|id| id == "C04-09"),
            "{silver_false:?}"
        );
        let silver = cat.match_cells_for_text(&[], "국제 은 가격이 올랐다");
        assert!(silver.iter().any(|id| id == "C04-09"), "{silver:?}");

        let ship = cat.match_cells_for_text(&[], "the ship sailed at dawn");
        assert!(!ship.iter().any(|id| id == "C07-09"), "{ship:?}");
        let ip = cat.match_cells_for_text(&[], "신작 IP 흥행 돌풍");
        assert!(ip.iter().any(|id| id == "C07-09"), "{ip:?}");

        let supply = cat.match_cells_for_text(&[], "삼성전자 대규모 공급계약 체결");
        assert!(
            !supply.iter().any(|id| id == "C07-05"),
            "bare 계약 must not tag a supply contract as bio: {supply:?}"
        );
        let cdmo = cat.match_cells_for_text(&[], "삼성바이오로직스 CDMO 수주");
        assert!(cdmo.iter().any(|id| id == "C07-05"), "{cdmo:?}");
    }

    #[test]
    fn ascii_edges_reject_false_substrings_and_keep_hangul_neighbors() {
        let cat = catalog();
        assert!(ascii_edge_bounded("올해 ev판매 호조", "ev"));
        assert!(keyword_matches("EV", "ev판매"));
        assert!(keyword_matches("HBM", "hbm은"));
        assert!(keyword_matches("CB", "cb발행"));
        assert!(!ascii_edge_bounded("diffusion impairment", "fusion"));
        assert!(!ascii_edge_bounded("ecb 정책", "cb"));
        assert!(!ascii_edge_bounded("pcb prices", "cb"));
        assert!(!ascii_edge_bounded("iran blockade", "block"));
        assert!(!ascii_edge_bounded("prevent", "ev"));

        let diffusion = cat.match_cells_for_text(
            &[],
            "Systems Biology of Diffusion Impairment in Human Immunodeficiency Virus (HIV)",
        );
        assert!(!diffusion.iter().any(|id| id == "C04-03"), "{diffusion:?}");
        let ecb = cat.match_cells_for_text(&[], "ECB 정책위원 발언");
        assert!(!ecb.iter().any(|id| id == "C09-06"), "{ecb:?}");
        let pcb = cat.match_cells_for_text(&[], "Drives Up PCB Prices");
        assert!(!pcb.iter().any(|id| id == "C09-06"), "{pcb:?}");
        let blockade = cat.match_cells_for_text(&[], "Iran blockade");
        assert!(!blockade.iter().any(|id| id == "C09-07"), "{blockade:?}");

        let ev = cat.match_cells_for_text(&[], "북미 EV판매 호조");
        assert!(ev.iter().any(|id| id == "C06-02"), "{ev:?}");
        let hbm = cat.match_cells_for_text(&[], "HBM은 강세");
        assert!(hbm.iter().any(|id| id == "C03-02"), "{hbm:?}");
        let cb = cat.match_cells_for_text(&[], "CB발행 공시");
        assert!(cb.iter().any(|id| id == "C09-06"), "{cb:?}");

        let mixed = vec!["C09-06".to_string(), "C01-01".to_string()];
        let dropped = cat.match_cells_for_text(&mixed, "무관한 이야기");
        assert_eq!(dropped, vec!["C01-01".to_string()]);
        let only_mine = vec!["C09-06".to_string(), "C09-07".to_string()];
        assert_eq!(
            cat.match_cells_for_text(&only_mine, "무관한 이야기"),
            only_mine
        );
    }

    #[test]
    fn sector_routes_drop_cross_domain_and_clinical_mine_hints() {
        let cat = catalog();
        let clinical = route_text_to_cells(
            &cat,
            "c07_clinicaltrials_v2",
            "C07",
            &["C07-01".to_string(), "C07-02".to_string()],
            "Systems Biology of Diffusion Impairment in Human Immunodeficiency Virus (HIV)",
            &["005930".to_string()],
            -0.8,
        );
        assert!(
            !clinical
                .iter()
                .any(|id| id.starts_with("C04") || id == "C09-06" || id == "C09-07"),
            "{clinical:?}"
        );

        let trial = route_text_to_cells(
            &cat,
            "c07_clinicaltrials_v2",
            "C07",
            &["C07-01".to_string()],
            "Comparative Trial Of Disulfiram, Naltrexone And Acamprosate",
            &[],
            0.0,
        );
        assert!(
            !trial
                .iter()
                .any(|id| id.starts_with("C04") || id.starts_with("C06")),
            "{trial:?}"
        );
        assert!(
            clinical.iter().all(|id| id.starts_with("C07-")),
            "{clinical:?}"
        );
        let leaked = route_text_to_cells(
            &cat,
            "c07_fda_press_rss",
            "C07",
            &["C06-02".to_string(), "C07-01".to_string()],
            "FDA Approves First Treatment for Limb-Girdle Muscular Dystrophy",
            &[],
            0.0,
        );
        assert!(leaked.iter().all(|id| id.starts_with("C07-")), "{leaked:?}");

        let blockade = route_text_to_cells(
            &cat,
            "c02_aljazeera_rss",
            "C02",
            &["C02-01".to_string()],
            "Iran blockade",
            &[],
            0.0,
        );
        assert!(!blockade.iter().any(|id| id == "C09-07"), "{blockade:?}");

        let pcb = route_text_to_cells(
            &cat,
            "c03_trendforce",
            "C03",
            &["C03-02".to_string()],
            "Drives Up PCB Prices",
            &[],
            0.0,
        );
        assert!(!pcb.iter().any(|id| id == "C09-06"), "{pcb:?}");

        let ecb = route_text_to_cells(
            &cat,
            "c09_einfomax_rss",
            "C09",
            &["C09-01".to_string(), "C09-06".to_string()],
            "ECB 정책위원 발언",
            &[],
            0.0,
        );
        assert!(!ecb.iter().any(|id| id == "C09-06"), "{ecb:?}");

        let issued = route_text_to_cells(
            &cat,
            "c09_einfomax_rss",
            "C09",
            &["C09-01".to_string()],
            "CB발행 공시",
            &[],
            -0.4,
        );
        assert!(issued.iter().any(|id| id == "C09-06"), "{issued:?}");
        assert!(is_cross_sector_site("c09_einfomax_rss"));
        assert!(!is_cross_sector_site("c07_clinicaltrials_v2"));
    }

    fn stock<'a>(
        ticker: &'a str,
        name: &'a str,
        market: &'a str,
        security: &'a str,
    ) -> StockEligibilityInput<'a> {
        StockEligibilityInput {
            ticker,
            name_ko: name,
            market,
            security_type: security,
            leverage_factor: None,
            is_common_share: Some(true),
            is_spac: false,
            is_suspended: false,
            mine_blocked: false,
        }
    }

    #[test]
    fn blue_chip_guard_rejects_etf_preferred_and_non_kospi() {
        assert!(
            is_kospi_blue_chip_eligible(&stock("005930", "삼성전자", "KOSPI", "STOCK")).is_ok()
        );
        assert_eq!(
            is_kospi_blue_chip_eligible(&stock("091160", "KODEX 반도체", "KOSPI", "ETF")),
            Err(BlueChipReject::NotInCatalog)
        );
        assert_eq!(
            is_kospi_blue_chip_eligible(&stock("247540", "에코프로비엠", "KOSDAQ", "STOCK")),
            Err(BlueChipReject::NotInCatalog)
        );
        let mut preferred = stock("005930", "삼성전자우", "KOSPI", "STOCK");
        preferred.is_common_share = Some(false);
        assert_eq!(
            is_kospi_blue_chip_eligible(&preferred),
            Err(BlueChipReject::Preferred)
        );
        assert_eq!(
            is_kospi_blue_chip_eligible(&stock("005930", "삼성전자", "KOSDAQ", "STOCK")),
            Err(BlueChipReject::MarketNotKospi)
        );
        let mut mine = stock("005930", "삼성전자", "KOSPI", "STOCK");
        mine.mine_blocked = true;
        assert_eq!(
            is_kospi_blue_chip_eligible(&mine),
            Err(BlueChipReject::MineBlocked)
        );
    }
}
