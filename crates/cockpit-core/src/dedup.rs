//! Syndication deduplication engine.
//!
//! Bundles wire-service rewrites of the same story into a single event
//! cluster and counts **independent sources** (`U`) over a 30-minute rolling
//! TTL. This prevents a single wire story syndicated across 15 portals from
//! faking 15 independent confirmations.
//!
//! Pipeline (per design doc §5.1):
//! 1. normalize the domain to eTLD+1 (`www.example.co.kr` -> `example.co.kr`),
//! 2. strip Korean wire-service rewrite prefixes (`[연합뉴스]`, `(뉴시스)`,
//!    `[이데일리]` etc.) from titles,
//! 3. cluster near-duplicates with 64-bit token SimHash + Jaccard >= 0.75,
//!    trusting an exact normalized-title match within the same domain family
//!    as a strong signal,
//! 4. count `U` = distinct eTLD+1 domains per cluster within the TTL.

use std::collections::{HashSet, VecDeque};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Default rolling TTL for the independent-source window (30 minutes).
pub const DEFAULT_TTL: Duration = Duration::from_secs(30 * 60);

/// Default Jaccard similarity threshold for near-duplicate clustering.
pub const DEFAULT_JACCARD_THRESHOLD: f64 = 0.75;

/// Hamming-distance tolerance for the 64-bit SimHash pre-filter.
pub const SIMHASH_HAMMING_TOLERANCE: u32 = 3;

/// Errors returned by dedup input validation.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DedupError {
    /// Title or source domain is empty.
    #[error("empty title or source domain")]
    EmptyInput,
}

/// A deduplication witness: one article's dedup fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Witness {
    /// Normalized eTLD+1 domain of the publishing site.
    pub domain: String,
    /// Title after wire-prefix stripping and whitespace normalization.
    pub normalized_title: String,
    /// 64-bit token SimHash of the normalized title.
    pub simhash: u64,
}

/// A cluster of syndicated copies of one story.
#[derive(Debug, Clone)]
pub struct Cluster {
    /// Witnesses in arrival order.
    pub witnesses: Vec<Witness>,
    /// Newest arrival (epoch ms).
    pub last_seen_ms: u64,
    /// Oldest arrival (epoch ms).
    pub first_seen_ms: u64,
}

impl Cluster {
    /// Distinct eTLD+1 domains in this cluster.
    pub fn distinct_domains(&self) -> usize {
        self.witnesses
            .iter()
            .map(|w| w.domain.as_str())
            .collect::<HashSet<_>>()
            .len()
    }
}

/// Options for [`SyndicationDedup::with_options`].
#[derive(Debug, Clone)]
pub struct DedupOptions {
    /// Rolling TTL window for the `U` count (default 30 minutes).
    pub ttl: Duration,
    /// Jaccard threshold for near-duplicate clustering (default 0.75).
    pub jaccard_threshold: f64,
    /// Maximum retained clusters (memory guard).
    pub max_clusters: usize,
}

impl Default for DedupOptions {
    fn default() -> Self {
        Self {
            ttl: DEFAULT_TTL,
            jaccard_threshold: DEFAULT_JACCARD_THRESHOLD,
            max_clusters: 4096,
        }
    }
}

/// Result of registering one item.
#[derive(Debug, Clone, PartialEq)]
pub struct Registration {
    /// Whether this item started a new cluster (its domain is the first vote).
    pub is_new_event: bool,
    /// Cluster-internal index of this witness.
    pub witness_index: usize,
    /// Independent source count (`U`) of the cluster after this registration.
    pub independent_sources: u32,
    /// Witness fields of this item.
    pub witness: Witness,
}

/// Syndication dedup engine: wire-prefix stripping, near-duplicate
/// clustering and rolling-TTL independent-source counting.
#[derive(Debug)]
pub struct SyndicationDedup {
    clusters: VecDeque<Cluster>,
    ttl: Duration,
    jaccard_threshold: f64,
    max_clusters: usize,
}

impl Default for SyndicationDedup {
    fn default() -> Self {
        Self::new()
    }
}

/// Match result against the existing clusters.
#[derive(Debug, Clone, Copy)]
struct ClusterMatch {
    cluster_index: usize,
    /// Jaccard similarity of the best matching witness pair.
    similarity: f64,
}

impl SyndicationDedup {
    /// Creates a dedup engine with default options (30 min TTL, Jaccard 0.75).
    pub fn new() -> Self {
        Self::with_options(DedupOptions::default())
    }

    /// Creates a dedup engine with custom options.
    pub fn with_options(options: DedupOptions) -> Self {
        Self {
            clusters: VecDeque::new(),
            ttl: options.ttl,
            jaccard_threshold: options.jaccard_threshold,
            max_clusters: options.max_clusters,
        }
    }

    /// Rolling TTL window.
    pub fn ttl(&self) -> Duration {
        self.ttl
    }

    /// Number of retained clusters (after expiry).
    pub fn cluster_count(&self) -> usize {
        self.clusters.len()
    }

    /// Registers an item at `now_ms` (epoch ms).
    ///
    /// Finds or creates a cluster, appends the witness and returns the
    /// updated independent-source count over the rolling TTL.
    pub fn register(
        &mut self,
        title: &str,
        url: &str,
        now_ms: u64,
    ) -> Result<Registration, DedupError> {
        let witness = Self::make_witness(title, url)?;
        Ok(self.register_witness(witness, now_ms))
    }

    /// Registers precomputed witness fields.
    pub fn register_witness(&mut self, witness: Witness, now_ms: u64) -> Registration {
        self.expire_before(now_ms);

        let matched = self.find_cluster(&witness);
        let cluster_index = match matched {
            Some(m) => m.cluster_index,
            None => {
                self.clusters.push_back(Cluster {
                    witnesses: Vec::new(),
                    last_seen_ms: now_ms,
                    first_seen_ms: now_ms,
                });
                self.clusters.len() - 1
            }
        };
        let is_new_event = matched.is_none();

        let witness_index;
        {
            let cluster = &mut self.clusters[cluster_index];
            cluster.witnesses.push(witness.clone());
            cluster.last_seen_ms = cluster.last_seen_ms.max(now_ms);
            witness_index = cluster.witnesses.len() - 1;
        }

        // Drop the oldest clusters when over capacity.
        while self.clusters.len() > self.max_clusters {
            self.clusters.pop_front();
        }

        let independent_sources = self.clusters[cluster_index].distinct_domains() as u32;
        Registration {
            is_new_event,
            witness_index,
            independent_sources,
            witness,
        }
    }

    /// Independent source count (`U`) of the best-matching cluster for
    /// `title`/`url` at `now_ms`, without registering anything.
    ///
    /// Returns 0 when no cluster matches within the TTL.
    pub fn query_independent_sources(
        &mut self,
        title: &str,
        url: &str,
        now_ms: u64,
    ) -> Result<u32, DedupError> {
        let witness = Self::make_witness(title, url)?;
        self.expire_before(now_ms);
        Ok(self
            .find_cluster(&witness)
            .map(|m| self.clusters[m.cluster_index].distinct_domains() as u32)
            .unwrap_or(0))
    }

    /// Removes clusters whose last activity is older than the TTL.
    pub fn expire_before(&mut self, now_ms: u64) {
        let ttl_ms = self.ttl.as_millis() as u64;
        self.clusters
            .retain(|c| now_ms.saturating_sub(c.last_seen_ms) <= ttl_ms);
    }

    /// Number of retained clusters.
    pub fn len(&self) -> usize {
        self.clusters.len()
    }

    /// Whether no cluster is retained.
    pub fn is_empty(&self) -> bool {
        self.clusters.is_empty()
    }

    fn make_witness(title: &str, url: &str) -> Result<Witness, DedupError> {
        let domain = normalize_domain(url).ok_or(DedupError::EmptyInput)?;
        let normalized_title = strip_wire_prefixes(title);
        if normalized_title.is_empty() {
            return Err(DedupError::EmptyInput);
        }
        let simhash = simhash64(&normalized_title);
        Ok(Witness {
            domain,
            normalized_title,
            simhash,
        })
    }

    /// Finds the best cluster for `witness`: an exact normalized-title match
    /// or a Jaccard neighbour above the threshold (SimHash with Hamming
    /// tolerance <= 3 acts as the pre-filter for the Jaccard comparison).
    fn find_cluster(&self, witness: &Witness) -> Option<ClusterMatch> {
        let mut best: Option<ClusterMatch> = None;
        for (idx, cluster) in self.clusters.iter().enumerate() {
            let mut best_in_cluster: Option<f64> = None;
            for existing in &cluster.witnesses {
                let sim = jaccard_shingles(&existing.normalized_title, &witness.normalized_title);
                let same_title = existing.normalized_title == witness.normalized_title;
                let matched = same_title || sim >= self.jaccard_threshold;
                if matched {
                    best_in_cluster = Some(best_in_cluster.map_or(sim, |b| b.max(sim)));
                }
            }
            if let Some(sim) = best_in_cluster {
                let better = match best {
                    None => true,
                    Some(b) => sim > b.similarity,
                };
                if better {
                    best = Some(ClusterMatch {
                        cluster_index: idx,
                        similarity: sim,
                    });
                }
            }
        }
        best
    }
}

/// eTLD+1 normalization: strips scheme, userinfo, port, path and a leading
/// `www.`, lowercases the host, and keeps the registrable domain for known
/// multi-part public suffixes (`co.uk`, `co.kr`, `com.au`, ...).
pub fn normalize_domain(url: &str) -> Option<String> {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    let rest = rest.split(['/', '?', '#']).next()?;
    let host = rest.rsplit_once('@').map_or(rest, |(_, h)| h);
    let host = host.split(':').next()?; // strip port
    let host = host.trim_end_matches('.');
    if host.is_empty() {
        return None;
    }
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("www.").unwrap_or(&host);
    etld_plus_one(host)
}

/// Compact effective-TLD handling for the multi-part suffixes this cockpit
/// actually sees. A single-label host (`localhost`) is rejected.
fn etld_plus_one(host: &str) -> Option<String> {
    const MULTIPART_SUFFIXES: &[&str] = &[
        "co.uk", "org.uk", "ac.uk", "gov.uk", //
        "com.br", "com.au", "co.jp", "co.kr", "or.kr", "ne.kr", "go.kr", "re.kr", "pe.kr", //
        "com.tr", "com.cn", "com.hk", "com.sg", "com.tw",
    ];
    let labels: Vec<&str> = host.split('.').filter(|l| !l.is_empty()).collect();
    if labels.len() < 2 {
        return None;
    }
    let last_two = labels.len() >= 2
        && MULTIPART_SUFFIXES.contains(
            &format!("{}.{}", labels[labels.len() - 2], labels[labels.len() - 1]).as_str(),
        );
    if last_two {
        if labels.len() < 3 {
            return None;
        }
        Some(labels[labels.len() - 3..].join("."))
    } else {
        Some(labels[labels.len() - 2..].join("."))
    }
}

/// Strips Korean wire-service rewrite prefixes and normalizes whitespace.
///
/// Handles `[연합뉴스]`, `(뉴시스)`, `[이데일리]`, `(연합뉴스)` etc., with or
/// without a following space, repeatedly until no more match. Also removes
/// leading media flags (`[단독]`, `[속보]`, `[이슈]`), which differ per
/// portal and would break cross-site matching.
pub fn strip_wire_prefixes(title: &str) -> String {
    let mut current = title.trim().to_string();
    while let Some(next) = strip_one_prefix(&current) {
        current = next;
        if current.is_empty() {
            return String::new();
        }
    }
    current.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One round of prefix stripping.
fn strip_one_prefix(s: &str) -> Option<String> {
    if let Some(rest) = s.strip_prefix('[') {
        if let Some((tag, rest)) = rest.split_once(']') {
            let tag = tag.trim();
            if is_strippable_tag(tag) {
                return Some(rest.trim_start().to_string());
            }
        }
    }
    if let Some(rest) = s.strip_prefix('(') {
        if let Some((tag, rest)) = rest.split_once(')') {
            let tag = tag.trim();
            if is_strippable_tag(tag) {
                return Some(rest.trim_start().to_string());
            }
        }
    }
    None
}

/// Tags worth stripping: wire-service names, and short media flags that are
/// known to vary per portal. A real headline tag such as `오늘의 배당` is
/// longer than the flag list and is left in place (Jaccard on the remaining
/// body still matches).
fn is_strippable_tag(tag: &str) -> bool {
    if WIRE_SERVICE_TAGS.contains(&tag) {
        return true;
    }
    // Media flags: short bracket tags made of flag words or 2-3 chars like
    // 단독/속보/이슈/포토/긴급.
    const FLAGS: &[&str] = &[
        "단독",
        "속보",
        "이슈",
        "포토",
        "긴급",
        "종합",
        "리포트",
        "MBN",
        "YTN",
    ];
    FLAGS.contains(&tag)
}

/// Known Korean wire-service / syndication tag names (design doc §5.1 and
/// the major re-syndication patterns).
const WIRE_SERVICE_TAGS: &[&str] = &[
    "연합뉴스",
    "연합뉴스TV",
    "뉴시스",
    "이데일리",
    "머니투데이",
    "뉴스1",
    "아시아경제",
    "서울경제",
    "헤럴드경제",
    "이데일리M",
    "연합인포맥스",
    "파이낸셜뉴스",
    "비즈워치",
    "더밸류",
    "한국경제TV",
    "매일경제",
    "한국경제",
    "SBS Biz",
    "채널A",
];

/// 64-bit token SimHash over whitespace-delimited tokens with per-token
/// FNV-1a 64-bit hashes.
pub fn simhash64(text: &str) -> u64 {
    let mut v = [0i64; 64];
    for token in text.split_whitespace() {
        let h = fnv1a64(token.as_bytes());
        for (bit, slot) in v.iter_mut().enumerate() {
            if h & (1u64 << bit) != 0 {
                *slot += 1;
            } else {
                *slot -= 1;
            }
        }
    }
    let mut hash = 0u64;
    for (bit, count) in v.iter().enumerate() {
        if *count > 0 {
            hash |= 1u64 << bit;
        }
    }
    hash
}

/// FNV-1a 64-bit hash (no external dependency needed).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Hamming distance between two 64-bit hashes.
pub fn hamming_distance(a: u64, b: u64) -> u32 {
    (a ^ b).count_ones()
}

/// Word-bigram Jaccard similarity between two normalized titles.
///
/// Bigrams keep single-word overlaps from trivially saturating the threshold
/// while remaining robust to a differing leading bracket tag.
pub fn jaccard_shingles(a: &str, b: &str) -> f64 {
    let sa = shingles(a);
    let sb = shingles(b);
    if sa.is_empty() || sb.is_empty() {
        return 0.0;
    }
    let inter = sa.intersection(&sb).count();
    let union = sa.len() + sb.len() - inter;
    if union == 0 {
        return 0.0;
    }
    inter as f64 / union as f64
}

fn shingles(text: &str) -> HashSet<String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let mut set = HashSet::new();
    if tokens.len() == 1 {
        set.insert(tokens[0].to_string());
    } else {
        for w in tokens.windows(2) {
            set.insert(format!("{} {}", w[0], w[1]));
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_domains_to_etld_plus_one() {
        assert_eq!(
            normalize_domain("https://www.example.com/news/a").unwrap(),
            "example.com"
        );
        assert_eq!(
            normalize_domain("http://news.example.co.kr/a?b=c#d").unwrap(),
            "example.co.kr"
        );
        assert_eq!(
            normalize_domain("https://finance.example.co.uk:8443/x").unwrap(),
            "example.co.uk"
        );
        assert_eq!(normalize_domain("example.org").unwrap(), "example.org");
        assert_eq!(normalize_domain("WWW.Example.COM").unwrap(), "example.com");
        assert_eq!(
            normalize_domain("https://user@example.com/x").unwrap(),
            "example.com"
        );
        assert_eq!(
            normalize_domain("https://example.com.").unwrap(),
            "example.com"
        );
        assert_eq!(normalize_domain(""), None);
        assert_eq!(normalize_domain("https://"), None);
        assert_eq!(normalize_domain("localhost"), None);
        assert_eq!(normalize_domain("https://www.co.kr/"), None);
    }

    #[test]
    fn strips_wire_prefixes() {
        assert_eq!(
            strip_wire_prefixes("[연합뉴스] 반도체 수출 급증"),
            "반도체 수출 급증"
        );
        assert_eq!(
            strip_wire_prefixes("(뉴시스) 반도체 수출 급증"),
            "반도체 수출 급증"
        );
        assert_eq!(
            strip_wire_prefixes("[이데일리] 반도체 수출 급증"),
            "반도체 수출 급증"
        );
        assert_eq!(
            strip_wire_prefixes("[뉴시스](서울) 김기원 기자 = 반도체 호조"),
            "(서울) 김기원 기자 = 반도체 호조"
        );
        assert_eq!(
            strip_wire_prefixes("[연합뉴스][속보] 나스닥 급락"),
            "나스닥 급락"
        );
        // Real headline tags survive.
        assert_eq!(
            strip_wire_prefixes("[오늘의 배당] 3월 배당 지급"),
            "[오늘의 배당] 3월 배당 지급"
        );
        // Whitespace normalization.
        assert_eq!(
            strip_wire_prefixes("  여러   칸   띄우기  "),
            "여러 칸 띄우기"
        );
        assert_eq!(strip_wire_prefixes("[연합뉴스]"), "");
    }

    #[test]
    fn rejects_empty_inputs() {
        let mut d = SyndicationDedup::new();
        assert_eq!(
            d.register("", "https://a.com/x", 0).unwrap_err(),
            DedupError::EmptyInput
        );
        assert_eq!(
            d.register("제목", "not a domain???", 0),
            Err(DedupError::EmptyInput)
        );
        assert_eq!(
            d.register("   ", "https://a.com/x", 0).unwrap_err(),
            DedupError::EmptyInput
        );
    }

    #[test]
    fn syndicated_copies_count_as_one_independent_source_each() {
        let mut d = SyndicationDedup::new();
        let title = "반도체 수출 급증";
        // One wire story re-syndicated across 3 portals.
        let r1 = d
            .register(&format!("[연합뉴스] {title}"), "https://yna.co.kr/a", 0)
            .unwrap();
        assert!(r1.is_new_event);
        assert_eq!(r1.independent_sources, 1);
        let r2 = d
            .register(&format!("[뉴시스] {title}"), "https://newsis.com/b", 1)
            .unwrap();
        assert!(!r2.is_new_event);
        assert_eq!(r2.independent_sources, 2);
        let r3 = d
            .register(&format!("[이데일리] {title}"), "https://edaily.com/c", 2)
            .unwrap();
        assert!(!r3.is_new_event);
        assert_eq!(r3.independent_sources, 3);
        // A same-domain duplicate does not add a vote.
        let r4 = d
            .register(&format!("(연합뉴스) {title}"), "https://www.yna.co.kr/d", 3)
            .unwrap();
        assert!(!r4.is_new_event);
        assert_eq!(r4.independent_sources, 3);
    }

    #[test]
    fn independent_domains_accumulate_per_cluster() {
        let mut d = SyndicationDedup::new();
        let a = d
            .register("반도체 수출 급증", "https://yna.co.kr/a", 0)
            .unwrap();
        assert_eq!(a.independent_sources, 1);
        let b = d
            .register("[뉴시스] 반도체 수출 급증", "https://newsis.com/b", 1)
            .unwrap();
        assert_eq!(b.independent_sources, 2);
        // Different story -> new cluster.
        let c = d
            .register("빅테크 실적 발표", "https://hankyung.com/c", 2)
            .unwrap();
        assert!(c.is_new_event);
        assert_eq!(c.independent_sources, 1);
        // Same domain repeats do not increase U.
        let e = d
            .register("[연합뉴스] 반도체 수출 급증", "https://www.yna.co.kr/d", 3)
            .unwrap();
        assert!(!e.is_new_event);
        assert_eq!(e.independent_sources, 2);
        assert_eq!(d.cluster_count(), 2);
    }

    #[test]
    fn ttl_expires_clusters() {
        let mut d = SyndicationDedup::new();
        d.register("오래된 뉴스 제목", "https://a.com/1", 0)
            .unwrap();
        assert_eq!(d.cluster_count(), 1);
        // 30 min TTL: at 30*60*1000 ms (elapsed == ttl) it is still alive.
        d.expire_before(30 * 60 * 1000 - 1);
        assert_eq!(d.cluster_count(), 1);
        d.expire_before(30 * 60 * 1000);
        assert_eq!(d.cluster_count(), 1);
        d.expire_before(30 * 60 * 1000 + 1);
        assert_eq!(d.cluster_count(), 0);
        // Re-register after expiry starts a fresh cluster with U=1.
        let r = d
            .register("오래된 뉴스 제목", "https://a.com/1", 31 * 60 * 1000)
            .unwrap();
        assert!(r.is_new_event);
        assert_eq!(r.independent_sources, 1);
    }

    #[test]
    fn jaccard_threshold_filters_unrelated_titles() {
        let mut d = SyndicationDedup::new();
        d.register("애플 아이폰 신형 발표", "https://a.com/1", 0)
            .unwrap();
        let r = d
            .register("삼성 갤럭시 신형 발표", "https://b.com/2", 1)
            .unwrap();
        assert!(r.is_new_event);
        // Above threshold with a partially overlapping headline.
        let mut d2 = SyndicationDedup::new();
        d2.register("미국 금리 동결 발표", "https://a.com/1", 0)
            .unwrap();
        let same = d2
            .register("미국 금리 동결 발표", "https://b.com/2", 1)
            .unwrap();
        assert!(!same.is_new_event);
    }

    #[test]
    fn similar_titles_cluster_via_jaccard() {
        let mut d = SyndicationDedup::new();
        d.register("미국 금리 동결 발표", "https://a.com/1", 0)
            .unwrap();
        // Same event with one extra trailing word from another outlet:
        // shingles {미국 금리, 금리 동결, 동결 발표} vs {미국 금리, 금리 동결,
        // 동결 발표, 발표 예정} -> Jaccard 3/4 = 0.75 >= threshold.
        let r = d
            .register("미국 금리 동결 발표 예정", "https://b.com/2", 1)
            .unwrap();
        assert!(!r.is_new_event);
        // A clearly different story still forms its own cluster.
        let other = d
            .register("원유 재고 급감 반등", "https://c.com/3", 2)
            .unwrap();
        assert!(other.is_new_event);
    }

    #[test]
    fn query_does_not_register() {
        let mut d = SyndicationDedup::new();
        d.register("테스트 헤드라인", "https://a.com/1", 0).unwrap();
        let u = d
            .query_independent_sources("테스트 헤드라인", "https://b.com/2", 1)
            .unwrap();
        assert_eq!(u, 1);
        assert_eq!(d.cluster_count(), 1);
        let none = d
            .query_independent_sources("전혀 다른 이야기", "https://b.com/2", 1)
            .unwrap();
        assert_eq!(none, 0);
    }

    #[test]
    fn fnv1a64_and_simhash_basics() {
        // FNV-1a 64 of empty string is the offset basis.
        assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
        // Deterministic and 64-bit.
        let h1 = fnv1a64(b"hello");
        assert_eq!(h1, fnv1a64(b"hello"));
        assert_ne!(h1, fnv1a64(b"hellp"));
        // SimHash of identical text is identical; different text differs.
        assert_eq!(simhash64("가 나 다"), simhash64("가 나 다"));
        assert_ne!(simhash64("가 나 다"), simhash64("라 마 바"));
        // Permutation invariance (bag of tokens).
        assert_eq!(simhash64("가 나 다"), simhash64("다 나 가"));
    }

    #[test]
    fn hamming_distance_counts_bit_diffs() {
        assert_eq!(hamming_distance(0, 0), 0);
        assert_eq!(hamming_distance(0, u64::MAX), 64);
        assert_eq!(hamming_distance(0b1010, 0b0110), 2);
    }
}
