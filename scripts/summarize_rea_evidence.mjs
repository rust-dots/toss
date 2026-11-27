import fs from "fs";
import path from "path";

const root = "C:\\Users\\권을\\Documents\\toss";
const evidenceDir = path.join(root, "rea-evidence");

function extractBetween(text, regex) {
  const out = [];
  let m;
  while ((m = regex.exec(text)) !== null) {
    out.push(m[1] || m[0]);
  }
  return [...new Set(out)];
}

function summarizeOne(filePath) {
  const raw = JSON.parse(fs.readFileSync(filePath, "utf8"));
  const rec = raw.records?.[0] || {};
  const nr = rec.normalized_result || {};
  const items = nr.events?.items || [];

  // Pair requests and responses by transaction_id
  const txMap = new Map();
  const websockets = [];
  for (const ev of items) {
    if (ev.kind === "request") {
      txMap.set(ev.transaction_id, {
        transaction_id: ev.transaction_id,
        method: ev.method,
        url: ev.url?.url || null,
        origin: ev.url?.origin || null,
        query_params: ev.url?.query_parameter_names || [],
        resource_type: ev.resource_type || null,
        request_body: null,
        status: null,
        response_content_type: null,
        failure: ev.failure || null,
      });
    } else if (ev.kind === "network-content" && ev.phase === "request") {
      const t = txMap.get(ev.transaction_id);
      if (t && ev.body && ev.body.state === "captured") {
        t.request_body = ev.body.text ?? ev.body.preview ?? ev.body.bytes_base64 ?? null;
      }
    } else if (ev.kind === "response") {
      const t = txMap.get(ev.transaction_id);
      if (t) {
        t.status = ev.status;
        t.failure = ev.failure || t.failure;
        if (ev.header_names) t.response_headers = ev.header_names;
      }
    } else if (ev.kind === "websocket" || String(ev.kind).includes("ws")) {
      websockets.push(ev);
    }
  }

  const allTxs = [...txMap.values()];
  const interesting = allTxs.filter(t =>
    ["document", "xhr", "fetch", "websocket", "other"].includes(t.resource_type) ||
    /json|xml|rss|feed|api|ajax|todaydisclosure|sub|scfi|openapi|asyncapi/i.test(t.url || "")
  );

  // Inspect DOM/end state
  const endObj = nr.at_end || nr.final || nr.end || {};
  const domText =
    typeof nr.dom === "string" ? nr.dom :
    typeof endObj.dom === "string" ? endObj.dom :
    typeof nr.final_dom === "string" ? nr.final_dom :
    JSON.stringify(endObj.dom || nr.dom || "");

  const finalUrl =
    nr.url?.url || nr.url || endObj.url?.url || endObj.url || allTxs[0]?.url || null;

  const altFeeds = extractBetween(domText, /<link[^>]+type=["']application\/(?:rss|atom)\+xml["'][^>]*>/gi);
  const hrefFeeds = extractBetween(domText, /href=["']([^"']*(?:rss|feed|atom|xml|openapi\.json|asyncapi\.json)[^"']*)["']/gi);
  const formActions = extractBetween(domText, /<form[^>]+action=["']([^"']+)["'][^>]*>/gi);
  const ajaxHints = extractBetween(domText, /['"](\/[A-Za-z0-9_\/.\-]+(?:\.do|\.json|\.xml|api\/[^'"]+))['"]/g).slice(0, 40);
  const challengeSignals = extractBetween(domText, /(cloudflare|captcha|access denied|just a moment|403 forbidden|로그인|페이월|bot detection)/gi);

  return {
    file: path.basename(filePath),
    evidence_id: rec.evidence_id || null,
    normalized_result_keys: Object.keys(nr),
    browser: nr.browser || null,
    completeness: nr.completeness || null,
    duration_ms: nr.duration_ms || null,
    final_url: finalUrl,
    total_requests: allTxs.length,
    websockets,
    interesting_requests: interesting.slice(0, 50),
    dom_length: domText.length,
    alt_feed_tags: altFeeds,
    feed_or_spec_hrefs: hrefFeeds.slice(0, 30),
    form_actions: formActions,
    ajax_path_hints: ajaxHints,
    challenge_signals: challengeSignals,
    limitations: rec.limitations || []
  };
}

const files = fs.readdirSync(evidenceDir)
  .filter(f => f.endsWith(".evidence.json"))
  .sort();

const summary = {
  generated_at: new Date().toISOString(),
  count: files.length,
  targets: {}
};

for (const f of files) {
  const key = f.replace(/\.evidence\.json$/, "");
  summary.targets[key] = summarizeOne(path.join(evidenceDir, f));
}

const outPath = path.join(evidenceDir, "DISCOVERY_SUMMARY.json");
fs.writeFileSync(outPath, JSON.stringify(summary, null, 2), "utf8");
console.log("Wrote", outPath, "targets=", Object.keys(summary.targets));
for (const [k, v] of Object.entries(summary.targets)) {
  console.log(`\n=== ${k} (${v.evidence_id}) ===`);
  console.log("final_url:", v.final_url, "total_requests:", v.total_requests, "dom_len:", v.dom_length);
  console.log("nr_keys:", v.normalized_result_keys);
  console.log("interesting:", v.interesting_requests.map(r => `${r.method} ${r.status} [${r.resource_type}] ${r.url} ${r.request_body ? "BODY=" + String(r.request_body).slice(0, 120) : ""}`));
  console.log("alt_feeds:", v.alt_feed_tags);
  console.log("feed_hrefs:", v.feed_or_spec_hrefs);
  console.log("form_actions:", v.form_actions);
  console.log("ajax_hints:", v.ajax_path_hints.slice(0, 15));
  console.log("challenges:", v.challenge_signals);
}
