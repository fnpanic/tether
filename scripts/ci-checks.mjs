// The two decisions of .github/workflows/checks.yml. Tests: node --test scripts/ci-checks.test.mjs
//   git diff --name-only <base> <head> | node scripts/ci-checks.mjs areas    prints <area>=true|false
//   NEEDS='${{ toJSON(needs) }}' node scripts/ci-checks.mjs verdict          exit 1 unless every job passed
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// What each job builds or reads, across folders too (`#[path]`, include_str!, path dependencies).
const AREAS = {
  desktop: [/^apps\/(desktop|quick)\//, /^apps\/build_common\.rs$/, /^crates\//, /^patches\//, /^tools\/oidc-mock\//, /^server\/api\/patched\//, /^docs\/policy\.md$/],
  manage: [/^apps\/(manage|build_common\.rs$)/, /^apps\/desktop\/src-tauri\/src\/(oidc|proxy)\.rs$/, /^crates\/tether-trust\//, /^server\/(api|cloudflare|manage|caddy)\//],
  server: [/^(server|deploy|crates|patches)\//, /^tools\/(macbuild|oidc-mock|monitor-publish|load|turn-bench)\//, /^apps\/manage\/src-tauri\/src\/keys\.rs$/],
  ui: [/^apps\/\w+\/(?!src-tauri\/)/, /^apps\/manage\/src-tauri\/src\/service\.rs$/, /^tools\/ui-audit\.mjs$/, /^server\/cloudflare\//, /^docs\/examples\//],
};
// Read by no job (docs/policy.md is: a desktop test compares it with the code; docs/examples/ is part of Tether Manage).
const NONE = [/^docs\/(?!policy\.md$|examples\/)/, /(?<!^docs\/policy)\.md$/, /^LICENSE$/, /^\.github\/ISSUE_TEMPLATE\//, /^certs\//, /^paseo-tunnel\//, /^tools\/(bench|proxy-bench|release|vm)\//, /^tools\/load\/results\//, /^apps\/manage\/screenshots\//];

/** The areas whose jobs must run for these changed files. A file no rule knows (a workflow, scripts/, a new folder) runs everything. */
export function areas(files) {
  const out = Object.fromEntries(Object.keys(AREAS).map((a) => [a, false]));
  for (const f of files) {
    if (NONE.some((r) => r.test(f))) continue;
    const hit = Object.keys(AREAS).filter((a) => AREAS[a].some((r) => r.test(f)));
    for (const a of hit.length ? hit : Object.keys(AREAS)) out[a] = true;
  }
  return out;
}

/** Problems in the `needs` of the summary job. A job may be skipped only when it is named after an area that did not change (`<area>` or `<area>-…`). */
export function verdict(needs) {
  const changed = needs.changes?.outputs ?? {};
  return Object.entries(needs)
    .filter(([job, { result }]) => !(result === "success" || (result === "skipped" && needs.changes?.result === "success" && changed[job.split("-")[0]] === "false")))
    .map(([job, { result }]) => `${job}: ${result}`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.argv[2] === "areas") {
    for (const [a, v] of Object.entries(areas(readFileSync(0, "utf8").split("\n").filter(Boolean)))) console.log(`${a}=${v}`);
  } else if (process.argv[2] === "verdict") {
    const needs = JSON.parse(process.env.NEEDS);
    for (const [job, { result }] of Object.entries(needs)) console.log(`${job}: ${result}`);
    const bad = verdict(needs);
    if (bad.length) console.error(`not passed: ${bad.join(", ")}`);
    process.exit(bad.length ? 1 : 0);
  } else {
    console.error("usage: ci-checks.mjs areas|verdict");
    process.exit(2);
  }
}
