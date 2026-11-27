#!/usr/bin/env node
import fs from "node:fs";
import path from "node:path";

const ROOT = process.cwd();
const files = fs
  .readdirSync(path.join(ROOT, "connectors"))
  .filter((f) => f.endsWith(".spec.json"))
  .sort();

const health = JSON.parse(
  fs.readFileSync(path.join(ROOT, "rea-evidence/ROUTE_HEALTH_REPORT.json"), "utf8")
);
const catalog = JSON.parse(
  fs.readFileSync(path.join(ROOT, "config/cell_catalog.json"), "utf8")
);

const probeBySite = new Map((health.probes ?? []).map((p) => [p.site_id, p]));
const byCategory = {};
const byTier = {};
const byFeasibility = {};
const byProtocol = {};
const byProbeStatus = {};
const cellToSites = Object.fromEntries(catalog.cells.map((c) => [c.cell_id, []]));

const connectors = files.map((f) => {
  const spec = JSON.parse(fs.readFileSync(path.join(ROOT, "connectors", f), "utf8"));
  byCategory[spec.category] = (byCategory[spec.category] || 0) + 1;
  byTier[spec.route_tier] = (byTier[spec.route_tier] || 0) + 1;
  byFeasibility[spec.feasibility] = (byFeasibility[spec.feasibility] || 0) + 1;
  byProtocol[spec.protocol] = (byProtocol[spec.protocol] || 0) + 1;

  for (const cid of spec.default_cells ?? []) {
    if (cellToSites[cid] && !cellToSites[cid].includes(spec.site_id)) {
      cellToSites[cid].push(spec.site_id);
    }
  }

  const pr = probeBySite.get(spec.site_id);
  const pStatus = pr ? pr.status : "UNPROBED_KEY_REQUIRED";
  byProbeStatus[pStatus] = (byProbeStatus[pStatus] || 0) + 1;

  return {
    site_id: spec.site_id,
    spec_file: `connectors/${f}`,
    category: spec.category,
    domain: spec.domain,
    protocol: spec.protocol,
    route_tier: spec.route_tier,
    feasibility: spec.feasibility,
    method: spec.method,
    url: spec.url,
    poll_sec: spec.poll_sec,
    token_bucket_per_min: spec.token_bucket_per_min,
    trust_weight: spec.trust_weight,
    auth_env: spec.auth_env ?? [],
    default_cells: spec.default_cells ?? [],
    rea_evidence_ref: spec.rea_evidence_ref ?? null,
    limitations: spec.limitations ?? [],
    probe: pr
      ? {
          status: pr.status,
          http_status: pr.http_status ?? null,
          ms: pr.ms ?? null,
          format: pr.format ?? null,
          note: pr.note ?? null,
        }
      : null,
  };
});

const uncovered = Object.entries(cellToSites)
  .filter(([, sites]) => sites.length === 0)
  .map(([cid]) => cid);

const cells = catalog.cells.map((c) => ({
  cell_id: c.cell_id,
  window_id: c.window_id,
  title_ko: c.title_ko,
  is_mine_shield: Boolean(c.is_mine_shield),
  connector_site_ids: cellToSites[c.cell_id] ?? [],
}));

const registry = {
  schema_version: "1.0.0",
  generated_at: new Date().toISOString(),
  app_mode: "READ_ONLY_RECOMMENDATION_ONLY",
  zero_order_surface: true,
  total_connectors: connectors.length,
  cell_coverage: {
    total_cells: catalog.cells.length,
    covered_cells: catalog.cells.length - uncovered.length,
    coverage_pct: Number((((catalog.cells.length - uncovered.length) / catalog.cells.length) * 100).toFixed(2)),
    uncovered_cells: uncovered,
  },
  summary: {
    by_category: byCategory,
    by_tier: byTier,
    by_feasibility: byFeasibility,
    by_protocol: byProtocol,
    by_probe_status: byProbeStatus,
  },
  cells,
  connectors,
};

const outPath = path.join(ROOT, "connectors/registry.json");
fs.writeFileSync(outPath, JSON.stringify(registry, null, 2) + "\n", "utf8");
console.log(
  JSON.stringify(
    {
      out: "connectors/registry.json",
      total_connectors: registry.total_connectors,
      cell_coverage: registry.cell_coverage,
      summary: registry.summary,
      health_summary: health.summary,
    },
    null,
    2
  )
);
