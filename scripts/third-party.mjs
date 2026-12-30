// Licence notices of the third-party code inside a download: Rust crates, npm packages, vcpkg
// libraries. Runs as a part of every app build (npm run licenses, tauri.conf.json) and of
// scripts/package-relay.sh. Tests: node --test scripts/third-party.test.mjs
//   node scripts/third-party.mjs <out.html|out.txt> <Cargo.toml>... [--npm <dir>] [--vcpkg] [--target <triple>] [--features <a,b>]
// `--features`: these instead of the default ones. Fails rather than leaving something out: without the sources of a dependency there are no notices.
import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync, statSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const NOTICE = /^(un)?(licen[cs]e|copying|copyright|notice|patents)/i;
const NOT_SHIPPED = /^(\..*|tests?|examples?|bench(es)?|docs?|assets)$/i;
/**
 * The licence texts in a package's own folder, with `deep` also those of code bundled further down
 * (libsodium-sys/libsodium/LICENSE). Source files with such a name (license.rs) are none.
 */
export function texts(dir, deep = false) {
  const entries = readdirSync(dir, { withFileTypes: true }).sort((a, b) => (a.name < b.name ? -1 : 1));
  const own = entries
    .filter((e) => NOTICE.test(e.name) && !/\.(rs|js|mjs|cjs|ts|json|toml|html|spdx)$/i.test(e.name) && statSync(join(dir, e.name)).isFile())
    .map((e) => readFileSync(join(dir, e.name), "utf8").replace(/\r\n?/g, "\n").trim())
    .filter(Boolean);
  const below = deep ? entries.filter((e) => e.isDirectory() && !NOT_SHIPPED.test(e.name)) : [];
  return [...new Set([...own, ...below.flatMap((e) => texts(join(dir, e.name), true))])];
}

/** Packages that end up in the program: reached from the root without dev- and build-dependencies. */
export function shipped(meta) {
  const nodes = new Map(meta.resolve.nodes.map((n) => [n.id, n]));
  const seen = new Set();
  const todo = [meta.resolve.root];
  while (todo.length) {
    const id = todo.pop();
    if (seen.has(id)) continue;
    seen.add(id);
    for (const d of nodes.get(id).deps) if (d.dep_kinds.some((k) => k.kind === null)) todo.push(d.pkg);
  }
  seen.delete(meta.resolve.root);
  return meta.packages.filter((p) => seen.has(p.id));
}

function crates(manifest, target, features) {
  const args = ["metadata", "--format-version", "1", "--locked", "--manifest-path", manifest, ...(target ? ["--filter-platform", target] : []), ...(features ? ["--no-default-features", "--features", features] : [])];
  const meta = JSON.parse(execFileSync("cargo", args, { maxBuffer: 1 << 28, stdio: ["ignore", "pipe", "inherit"] }));
  return shipped(meta).map((p) => {
    const dir = dirname(p.manifest_path);
    // Our own crates (no source) lie in this repository, next to build output and other packages.
    const bundled = p.source ? texts(dir, true) : [];
    let found = texts(dir);
    // A crate of a git workspace: the licence lies in the folders above, up to the checkout's own.
    for (let up = dir; !found.length && p.source?.startsWith("git+") && !existsSync(join(up, ".git")) && dirname(up) !== up; ) {
      up = dirname(up);
      found = texts(up);
    }
    return { name: `${p.name} ${p.version}`, license: p.license ?? (p.license_file ? "see below" : ""), by: p.authors.join(", "), url: p.repository ?? p.homepage ?? "", texts: [...new Set([...found, ...bundled])] };
  });
}

/** The copyright notices on top of a package's program, which its licence files can lack: xterm.js
 *  contains parts of VS Code. */
function onTop(dir) {
  const { module, main } = existsSync(join(dir, "package.json")) ? JSON.parse(readFileSync(join(dir, "package.json"), "utf8")) : {};
  const file = [module, main].filter(Boolean).map((f) => join(dir, f)).find((f) => /\.[cm]?js$/.test(f) && existsSync(f));
  const [top] = (file && readFileSync(file, "utf8").match(/^(\s*(\/\*[^]*?\*\/|\/\/.*))+/)) ?? [""];
  return /copyright/i.test(top) ? [top.replace(/\r\n?/g, "\n").trim()] : [];
}

export function npm(dir) {
  const lock = JSON.parse(readFileSync(join(dir, "package-lock.json"), "utf8")).packages;
  return Object.entries(lock)
    .filter(([path, p]) => path && !p.dev && !p.devOptional && !(p.optional && !existsSync(join(dir, path))))
    .map(([path, p]) => ({ name: `${path.split("node_modules/").pop()} ${p.version}`, license: p.license ?? "", by: "", url: "", texts: [...texts(join(dir, path)), ...onTop(join(dir, path))] }));
}

/** One triplet is enough: every platform builds the same library versions (vendor/rustdesk/vcpkg.json). */
export function vcpkg(root) {
  const triplet = readdirSync(root).find((t) => t !== "vcpkg" && existsSync(join(root, t, "share")));
  if (!triplet) throw new Error(`no vcpkg libraries below ${root}`);
  const share = join(root, triplet, "share");
  return readdirSync(share)
    .filter((n) => !n.startsWith("vcpkg-") && existsSync(join(share, n, "copyright")))
    .map((n) => ({ name: n, license: "", by: "", url: "", texts: texts(join(share, n)) }));
}

/** One text: what is inside, then each licence text once with the packages it belongs to. */
export function render(packages) {
  const byName = [...new Map(packages.map((p) => [p.name, p])).values()].sort((a, b) => (a.name < b.name ? -1 : 1));
  const groups = new Map();
  for (const p of byName) for (const t of p.texts) groups.set(t, [...(groups.get(t) ?? []), p.name]);
  const line = (p) => [`${p.name}${p.license && `: ${p.license}`}`, p.texts.length ? "" : p.by, p.texts.length ? "" : p.url].filter(Boolean).join(" · ");
  const rule = "=".repeat(78);
  return [
    "Third-party software in this download, with its licences.",
    "Written in Rust: the program also contains the Rust standard library (MIT or Apache-2.0, The Rust Project contributors).",
    "",
    ...byName.map(line),
    ...[...groups].flatMap(([t, names]) => ["", rule, names.join(", "), rule, "", t]),
    "",
  ].join("\n");
}

/** Wraps the lines without its style too: Tether Manage's service serves it under a policy that blocks one. */
export const html = (text) =>
  `<!doctype html><meta charset="utf-8"><title>Third-party licences</title><style>:root{color-scheme:light dark}pre{white-space:pre-wrap;font:11px/1.5 monospace}</style><meta name="color-scheme" content="light dark"><pre wrap>${text.replace(/&/g, "&amp;").replace(/</g, "&lt;")}</pre>\n`;

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const args = process.argv.slice(2);
  const option = (name) => (args.includes(name) ? args.splice(args.indexOf(name), 2)[1] : undefined);
  const npmDir = option("--npm");
  // Tauri names the target of the build; a universal Mac app holds the same crates for both processors.
  const target = (option("--target") ?? process.env.TAURI_ENV_TARGET_TRIPLE)?.replace("universal-", "aarch64-");
  const features = option("--features");
  const native = args.includes("--vcpkg") && args.splice(args.indexOf("--vcpkg"), 1);
  const [out, ...manifests] = args;
  if (!out || !manifests.length) {
    console.error("usage: third-party.mjs <out.html|out.txt> <Cargo.toml>... [--npm <dir>] [--vcpkg] [--target <triple>] [--features <a,b>]");
    process.exit(2);
  }
  const root = process.env.VCPKG_INSTALLED_ROOT ?? (process.env.VCPKG_ROOT && join(process.env.VCPKG_ROOT, "installed"));
  if (native && !root) throw new Error("set VCPKG_ROOT: the licences of the native libraries are read there");
  const all = [...manifests.flatMap((m) => crates(m, target, features)), ...(npmDir ? npm(npmDir) : []), ...(native ? vcpkg(root) : [])];
  const text = render(all);
  writeFileSync(out, out.endsWith(".html") ? html(text) : text);
  console.log(`${out}: ${all.length} packages, ${all.filter((p) => !p.texts.length).length} without a licence text of their own`);
}
