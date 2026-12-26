// The files of a release out of one run of .github/workflows/desktop.yml. Tests: node --test scripts/release-files.test.mjs
//   node scripts/release-files.mjs check                        exit 1 unless this checkout can become a release
//   node scripts/release-files.mjs collect <artifacts> <out>    the run's files in the folders of dist/, with SHA256SUMS
import { createHash } from "node:crypto";
import { copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

/** What stops a release build: a value that is not set, apps with different versions, a tag of another version. */
export function problems(env, versions) {
  const out = ["TETHER_SERVER", "TETHER_PUB_KEY", "TETHER_ADMIN_PUB_KEY", "TETHER_UPDATER_PUB_KEY"]
    .filter((v) => !env[v]?.trim())
    .map((v) => `${v} is missing: store it as a repository secret (docs/getting-started.md, "Without a build PC")`);
  const [version, ...others] = new Set(Object.values(versions));
  if (others.length) out.push(`the apps have different versions: ${Object.entries(versions).map(([f, v]) => `${f} ${v}`).join(", ")}`);
  if (env.GITHUB_REF_TYPE === "tag" && env.GITHUB_REF_NAME !== `v${version}`) out.push(`the tag is ${env.GITHUB_REF_NAME}, the apps have version ${version}`);
  return out;
}

export function versions() {
  const read = (f) => readFileSync(new URL(`../apps/${f}`, import.meta.url), "utf8");
  return Object.fromEntries(["desktop", "quick", "manage"].flatMap((app) => [
    ...["package.json", "src-tauri/tauri.conf.json"].map((f) => [`${app}/${f}`, JSON.parse(read(`${app}/${f}`)).version]),
    [`${app}/src-tauri/Cargo.toml`, read(`${app}/src-tauri/Cargo.toml`).match(/^version = "(.*)"/m)[1]],
  ]));
}

/** Copies the files of version `v` from the downloaded artifacts and returns the text of SHA256SUMS. A missing file throws. */
export function collect(from, to, v) {
  const files = {
    [`tether-x86_64-pc-windows-msvc/Tether_${v}_x64-setup.exe`]: `windows/Tether_${v}_x64-setup.exe`,
    "tetherqs-x86_64-pc-windows-msvc/TetherQS.exe": `quick/TetherQS-${v}.exe`,
    "tether-manage/tether-manage.exe": `manage/Tether Manage ${v}.exe`,
    [`tether-macos-universal/Tether_${v}_universal.dmg`]: `macos/Tether_${v}_universal.dmg`,
    [`tether-macos-universal/Tether_${v}_universal.app.tar.gz`]: `macos/Tether_${v}_universal.app.tar.gz`,
    [`tether-macos-universal/TetherQS-${v}-universal.zip`]: `macos/TetherQS-${v}-universal.zip`,
    "tether-relay/tether-server.tar.gz": `relay/tether-server-${v}-linux-x86_64.tar.gz`,
    "tether-manage-service/tether-manage-server.tar.gz": `manage/tether-manage-server-${v}-linux-x86_64.tar.gz`,
  };
  let sums = "";
  for (const [src, dst] of Object.entries(files)) {
    mkdirSync(dirname(join(to, dst)), { recursive: true });
    copyFileSync(join(from, src), join(to, dst));
    sums += `${createHash("sha256").update(readFileSync(join(to, dst))).digest("hex")}  ${dst}\n`;
  }
  writeFileSync(join(to, "SHA256SUMS"), sums);
  return sums;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , mode, from, to] = process.argv;
  const all = versions();
  if (mode === "check") {
    const bad = problems(process.env, all);
    for (const p of bad) console.error(`${process.env.GITHUB_ACTIONS ? "::error::" : "error: "}${p}`);
    process.exit(bad.length ? 1 : 0);
  } else if (mode === "collect" && to) {
    process.stdout.write(collect(from, to, all["desktop/src-tauri/tauri.conf.json"]));
  } else {
    console.error("usage: release-files.mjs check | collect <artifacts> <out>");
    process.exit(2);
  }
}
