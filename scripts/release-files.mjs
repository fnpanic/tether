// The files of a release. Tests: node --test scripts/release-files.test.mjs
//   node scripts/release-files.mjs check                        exit 1 unless this checkout can become a release
//   node scripts/release-files.mjs collect <artifacts> <out>    the files of one run of desktop.yml in the folders of dist/, with SHA256SUMS
//   node scripts/release-files.mjs version <x.y.z>              sets the version everywhere
//   node scripts/release-files.mjs record <folder> | release    steps of scripts/release.sh
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const ROOT = fileURLToPath(new URL("..", import.meta.url));
const sha256 = (data) => createHash("sha256").update(data).digest("hex");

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

// Every place in apps/ that holds the version: name, file, pattern.
const PLACES = [["desktop", "tether"], ["quick", "tether-quick"], ["manage", "tether-manage"]].flatMap(([app, crate]) => [
  [`${app}/package.json`, `${app}/package.json`, /(?<=^  "version": ")[^"]+/m],
  [`${app}/src-tauri/tauri.conf.json`, `${app}/src-tauri/tauri.conf.json`, /(?<=^  "version": ")[^"]+/m],
  [`${app}/src-tauri/Cargo.toml`, `${app}/src-tauri/Cargo.toml`, /(?<=^version = ")[^"]+/m],
  [`${app}/src-tauri/Cargo.lock`, `${app}/src-tauri/Cargo.lock`, new RegExp(`(?<=^name = "${crate}"\\r?\\nversion = ")[^"]+`, "m")],
]).concat([
  ["manage/package-lock.json", "manage/package-lock.json", /(?<=^  "version": ")[^"]+/m],
  ["manage/package-lock.json (packages)", "manage/package-lock.json", /(?<=^    "": \{\r?\n      "name": "tether-manage",\r?\n      "version": ")[^"]+/m],
]);

/** The version in every place; `read(file)`: a file of apps/. */
export function versions(read = (f) => readFileSync(join(ROOT, "apps", f), "utf8")) {
  return Object.fromEntries(PLACES.map(([name, file, at]) => [name, read(file).match(at)?.[0]]));
}

/** Sets the version in every place, or in none when one is not found. */
export function setVersion(v, apps = join(ROOT, "apps")) {
  if (!/^\d+\.\d+\.\d+$/.test(v)) throw new Error(`not a version: ${v}`);
  const text = {};
  for (const [name, file, at] of PLACES) {
    text[file] ??= readFileSync(join(apps, file), "utf8");
    if (!at.test(text[file])) throw new Error(`no version found in ${name}`);
    text[file] = text[file].replace(at, v);
  }
  for (const [file, t] of Object.entries(text)) writeFileSync(join(apps, file), t);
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
    sums += `${sha256(readFileSync(join(to, dst)))}  ${dst}\n`;
  }
  writeFileSync(join(to, "SHA256SUMS"), sums);
  return sums;
}

// What a person installs: file name, folder in dist/.
const installs = (v) => ({
  [`Tether_${v}_x64-setup.exe`]: "windows",
  [`TetherQS-${v}.exe`]: "quick",
  [`Tether Manage ${v}.exe`]: "manage",
  [`Tether_${v}_universal.dmg`]: "macos",
  [`Tether_${v}_universal.app.tar.gz`]: "macos",
  [`TetherQS-${v}-universal.zip`]: "macos",
});

/** Step 1 of release.sh: finds the six files below `folder`, checks which source they are built from and
 * writes them down in tools/release/builds.txt. Returns `[sha256, path]` of each. Anything wrong throws. */
export function record(folder, root = ROOT) {
  const git = (...a) => execFileSync("git", ["-C", root, ...a], { encoding: "utf8", maxBuffer: 1 << 26, stdio: ["ignore", "pipe", "pipe"] });
  const all = readdirSync(folder, { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).map((f) => join(f.parentPath, f.name));
  const setups = new Set(all.map((f) => basename(f).match(/^Tether_(\d+\.\d+\.\d+)_x64-setup\.exe$/)?.[1]).filter(Boolean));
  if (setups.size !== 1) throw new Error(`${folder} must hold the files of one version, found setups of: ${[...setups].join(", ") || "none"}`);
  const [version] = setups;
  const files = Object.keys(installs(version)).map((name) => {
    const found = all.filter((f) => basename(f) === name);
    if (found.length !== 1) throw new Error(`${name}: ${found.length ? `${found.length} files with this name` : "missing"} in ${folder}`);
    const data = readFileSync(found[0]);
    return { name, path: resolve(found[0]), data, sum: sha256(data) };
  });

  // The source link of the two plain programs (apps/build_common.rs); the setup and the Mac files are packed.
  const commits = [`TetherQS-${version}.exe`, `Tether Manage ${version}.exe`].map((name) => {
    const named = new Set([...files.find((f) => f.name === name).data.toString("latin1").matchAll(/\/tree\/([0-9a-f]{40})/g)].map((m) => m[1]));
    if (named.size !== 1) throw new Error(`${name} names ${named.size || "no"} source commit${named.size ? "s" : ""}`);
    return [...named][0];
  });
  const [commit] = commits;
  if (commits[1] !== commit) throw new Error(`TetherQS is built from ${commit}, Tether Manage from ${commits[1]}: build both from one commit`);
  const other = Object.entries(versions((f) => git("show", `${commit}:apps/${f}`))).filter(([, v]) => v !== version);
  if (other.length) throw new Error(`the files are ${version}, but their source ${commit} has another version: ${other.map(([f, v]) => `${f} ${v}`).join(", ")}`);

  const builds = join(root, "tools/release/builds.txt");
  const known = existsSync(builds) ? readFileSync(builds, "utf8").split(/\r?\n/).map((l) => l.split("  ")).filter(([v]) => v === version) : [];
  if (!files.every((f) => known.some(([, , sum, name]) => sum === f.sum && name === f.name))) {
    for (const old of new Set(known.map(([, c]) => c))) {
      const { status, stderr } = spawnSync("git", ["-C", root, "diff", "--quiet", old, commit, "--", "apps", "crates", "patches"], { encoding: "utf8" });
      if (status === 0) throw new Error(`${version} was already built from the same source (${old}). Use those files. A new build only for a verdict is not accepted.`);
      if (status !== 1) throw new Error(`cannot compare with the earlier build ${old}: ${stderr}`);
    }
    mkdirSync(dirname(builds), { recursive: true });
    appendFileSync(builds, files.map((f) => `${version}  ${commit}  ${f.sum}  ${f.name}\n`).join(""));
  }
  return files.map((f) => [f.sum, f.path]);
}

/** Step 3 of release.sh: puts the scanned files (`record`'s lines) into dist/, none before all are checked. */
export function release(sums, dist = join(ROOT, "dist")) {
  const version = basename(sums[0][1]).match(/\d+\.\d+\.\d+/)[0];
  const files = sums.map(([sum, path]) => {
    const [name, data] = [basename(path), readFileSync(path)];
    if (sha256(data) !== sum) throw new Error(`${name} changed since it was scanned`);
    const to = `${installs(version)[name]}/${name}`;
    const there = existsSync(join(dist, to));
    if (there && sha256(readFileSync(join(dist, to))) !== sum) throw new Error(`dist/${to} is there with other content`);
    return { to, data, sum, there };
  });
  // Under another name first: Tether Manage must never see half a file.
  const parts = files.filter((f) => !f.there).map((f) => [join(dist, `${f.to}.part`), join(dist, f.to), f.data]);
  try {
    for (const [part, , data] of parts) {
      mkdirSync(dirname(part), { recursive: true });
      writeFileSync(part, data);
    }
    for (const [part, to] of parts) renameSync(part, to);
  } finally {
    for (const [part] of parts) rmSync(part, { force: true });
  }
  const list = join(dist, "SHA256SUMS");
  const old = existsSync(list) ? readFileSync(list, "utf8").split(/\r?\n/).filter((l) => l && !files.some((f) => l.slice(66).replace(/^\.\//, "") === f.to)) : [];
  writeFileSync(list, [...old, ...files.map((f) => `${f.sum}  ${f.to}`), ""].join("\n"));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [, , mode, from, to] = process.argv;
  try {
    if (mode === "check") {
      const bad = problems(process.env, versions());
      for (const p of bad) console.error(`${process.env.GITHUB_ACTIONS ? "::error::" : "error: "}${p}`);
      process.exitCode = bad.length ? 1 : 0;
    } else if (mode === "collect" && to) {
      process.stdout.write(collect(from, to, versions()["desktop/src-tauri/tauri.conf.json"]));
    } else if (mode === "version" && from) {
      setVersion(from);
    } else if (mode === "record" && from) {
      for (const [sum, path] of record(from)) console.log(`${sum}  ${path}`);
    } else if (mode === "release") {
      release(readFileSync(0, "utf8").split(/\r?\n/).filter(Boolean).map((l) => [l.slice(0, 64), l.slice(66)]));
    } else {
      console.error("usage: release-files.mjs check | collect <artifacts> <out> | version <x.y.z> | record <folder> | release");
      process.exitCode = 2;
    }
  } catch (e) {
    console.error(`error: ${e.message}`);
    process.exitCode = 1;
  }
}
