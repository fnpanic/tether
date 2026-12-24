// Known advisories in the locked dependencies: cargo-audit over every Cargo.lock we build from (after
// scripts/bootstrap.sh also the relay's) and npm audit over the apps. Lists all of them, and fails when
// one is not in scripts/dep-audit-known.txt. Weekly in .github/workflows/scheduled.yml.
//   node scripts/dep-audit.mjs [--update]    (--update writes the list anew, after a review)
import { execFileSync, spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";

const ROOT = resolve(import.meta.dirname, "..");
const KNOWN = `${ROOT}/scripts/dep-audit-known.txt`;
const HEAD = `# Advisories known when this check was added, or reviewed since: <advisory> <package>. A new one fails the weekly check.
# Being listed says nothing about whether a program we ship uses the code. Written by dep-audit.mjs --update.
`;

/** Both audit tools exit non-zero when they find something: only an answer that is not JSON is an error. */
function json(cmd, args, cwd, shell = false) {
  const r = spawnSync(cmd, args, { cwd, shell, encoding: "utf8", maxBuffer: 1 << 28 });
  try {
    return JSON.parse(r.stdout);
  } catch {
    throw new Error(`${cmd} ${args.join(" ")} gave no result: ${r.error ?? r.stderr}`);
  }
}

const files = execFileSync("git", ["ls-files", "*Cargo.lock", "*package-lock.json"], { cwd: ROOT, encoding: "utf8" }).trim().split("\n");
const relay = "vendor/rustdesk-server/Cargo.lock";
if (!existsSync(`${ROOT}/${relay}`)) throw new Error(`${relay} is missing: run scripts/bootstrap.sh first`);

const found = new Map(); // "<id> <package>" -> lock files
const add = (id, pkg, file) => found.set(`${id} ${pkg}`, [...(found.get(`${id} ${pkg}`) ?? []), file]);
for (const f of [...files, relay]) {
  if (f.endsWith("Cargo.lock")) {
    for (const v of json("cargo", ["audit", "--json", "--file", f], ROOT).vulnerabilities.list) add(v.advisory.id, v.package.name, `${f} (${v.package.version})`);
  } else {
    // npm is npm.cmd on Windows, which needs a shell.
    const r = json("npm", ["audit", "--json"], resolve(ROOT, f, ".."), process.platform === "win32");
    if (!r.vulnerabilities) throw new Error(`npm audit of ${f}: ${JSON.stringify(r)}`);
    for (const [pkg, v] of Object.entries(r.vulnerabilities)) for (const a of v.via) if (a.url) add(a.url.split("/").pop(), pkg, f);
  }
}

if (process.argv.includes("--update")) writeFileSync(KNOWN, HEAD + [...found.keys()].sort().join("\n") + "\n");
const known = new Set(readFileSync(KNOWN, "utf8").split(/\r?\n/).filter((l) => l && !l.startsWith("#")));
const fresh = [...found].filter(([k]) => !known.has(k));
for (const k of known) if (!found.has(k)) console.log(`gone, remove it from dep-audit-known.txt: ${k}`);
console.log(`${files.length + 1} lock files, ${found.size} advisories, ${fresh.length} new`);
for (const [k, where] of fresh) console.log(`NEW ${k}: ${where.join(", ")}`);
process.exit(fresh.length ? 1 : 0);
