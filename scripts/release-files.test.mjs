import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { execFileSync, spawnSync } from "node:child_process";
import { appendFileSync, chmodSync, copyFileSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, dirname, join } from "node:path";
import { test } from "node:test";
import { collect, problems, record, release, setVersion, versions } from "./release-files.mjs";

const set = { TETHER_SERVER: "relay.example.com", TETHER_PUB_KEY: "a", TETHER_ADMIN_PUB_KEY: "b", TETHER_UPDATER_PUB_KEY: "c" };

test("missing values, mixed versions and another version's tag stop the build", () => {
  const v = { "desktop/package.json": "1.2.3", "manage/package.json": "1.2.3" };
  assert.deepEqual(problems(set, v), []);
  assert.deepEqual(problems({ ...set, GITHUB_REF_TYPE: "tag", GITHUB_REF_NAME: "v1.2.3" }, v), []);
  assert.match(problems({ ...set, TETHER_PUB_KEY: " " }, v).join(), /^TETHER_PUB_KEY is missing/);
  assert.equal(problems({}, v).length, 4);
  assert.match(problems(set, { ...v, "manage/package.json": "1.2.2" }).join(), /different versions: .*manage\/package\.json 1\.2\.2/);
  assert.match(problems({ ...set, GITHUB_REF_TYPE: "tag", GITHUB_REF_NAME: "v1.2.2" }, v).join(), /the tag is v1\.2\.2/);
});

test("this checkout has one version", () => {
  assert.equal(Object.keys(versions()).length, 14);
  assert.deepEqual(problems(set, versions()), []);
});

const APPS = ["desktop", "quick", "manage"];
const HOLD = [...APPS.flatMap((a) => ["package.json", "src-tauri/tauri.conf.json", "src-tauri/Cargo.toml", "src-tauri/Cargo.lock"].map((f) => `${a}/${f}`)), "manage/package-lock.json"];
const temp = (t) => {
  const dir = mkdtempSync(join(tmpdir(), "release-files-"));
  t.after(() => rmSync(dir, { recursive: true, force: true, maxRetries: 5 }));
  return dir;
};

test("one command sets the version in all 14 places, each wrong one is found", (t) => {
  const apps = temp(t);
  for (const f of HOLD) {
    mkdirSync(dirname(join(apps, f)), { recursive: true });
    copyFileSync(new URL(`../apps/${f}`, import.meta.url), join(apps, f));
  }
  const read = (f) => readFileSync(join(apps, f), "utf8");
  const [before, lines] = [versions(read)["desktop/package.json"], HOLD.map((f) => read(f).split("\n"))];
  setVersion("12.34.56", apps);
  assert.deepEqual([...new Set(Object.values(versions(read)))], ["12.34.56"]);
  const changed = HOLD.flatMap((f, i) => read(f).split("\n").filter((l, n) => l !== lines[i][n]));
  assert.equal(changed.length, 14, "nothing else changed");
  // Each place alone.
  for (const f of HOLD) {
    for (let at = -1, text = read(f); (at = text.indexOf("12.34.56", at + 1)) >= 0; ) {
      const v = versions((g) => (g === f ? `${text.slice(0, at)}9.9.9${text.slice(at + 8)}` : read(g)));
      assert.equal(problems(set, v).length, 1, f);
    }
  }
  assert.throws(() => setVersion("1.0", apps), /not a version/);
  writeFileSync(join(apps, "quick/src-tauri/Cargo.toml"), "[package]\n");
  assert.throws(() => setVersion(before, apps), /no version found in quick\/src-tauri\/Cargo\.toml/);
  assert.equal(versions(read)["desktop/package.json"], "12.34.56", "all or none");
});

/** A repository with the 14 places at 1.2.3 and `build(name)`: the six files of a build of its present commit. */
function repo(t) {
  const root = temp(t);
  const git = (...a) => execFileSync("git", ["-C", root, "-c", "user.name=t", "-c", "user.email=t@example.com", "-c", "core.autocrlf=false", "-c", "commit.gpgsign=false", ...a], { encoding: "utf8" }).trim();
  const commit = (file, text) => {
    mkdirSync(dirname(join(root, file)), { recursive: true });
    writeFileSync(join(root, file), text);
    git("add", "-A", "apps", "docs", "scripts");
    git("commit", "-qm", file);
    return git("rev-parse", "HEAD");
  };
  git("init", "-q");
  for (const f of HOLD) {
    mkdirSync(dirname(join(root, "apps", f)), { recursive: true });
    copyFileSync(new URL(`../apps/${f}`, import.meta.url), join(root, "apps", f));
  }
  setVersion("1.2.3", join(root, "apps"));
  mkdirSync(join(root, "docs"));
  mkdirSync(join(root, "scripts"));
  for (const f of ["release.sh", "release-files.mjs"]) copyFileSync(new URL(f, import.meta.url), join(root, "scripts", f));
  writeFileSync(join(root, "scripts/release-checks.sh"), `echo "$#" >>"$(dirname "$0")/../scanned"; exit "$SCAN"\n`);
  commit("docs/a.md", "a");
  let n = 0;
  const build = (name, { v = "1.2.3", quick = git("rev-parse", "HEAD"), manage = quick } = {}) => {
    const link = (c) => `\0https://github.com/x/tether/tree/${c}\0build ${++n}`;
    const files = { [`w/Tether_${v}_x64-setup.exe`]: `setup ${++n}`, [`w/TetherQS-${v}.exe`]: link(quick), [`Tether Manage ${v}.exe`]: link(manage),
      [`m/Tether_${v}_universal.dmg`]: `dmg ${n}`, [`m/Tether_${v}_universal.app.tar.gz`]: `app ${n}`, [`m/TetherQS-${v}-universal.zip`]: `zip ${n}`, "relay/other.tar.gz": "not one of them" };
    for (const [f, text] of Object.entries(files)) {
      mkdirSync(dirname(join(root, name, f)), { recursive: true });
      writeFileSync(join(root, name, f), text);
    }
    return join(root, name);
  };
  const builds = () => { try { return readFileSync(join(root, "tools/release/builds.txt"), "utf8").trimEnd().split("\n"); } catch { return []; } };
  return { root, git, commit, build, builds };
}

test("a build is written down once; the same source is not built twice", (t) => {
  const { root, git, commit, build, builds } = repo(t);
  const first = git("rev-parse", "HEAD");
  const a = build("a");
  const sums = record(a, root);
  assert.equal(sums.length, 6);
  assert.deepEqual(builds()[2], `1.2.3  ${first}  ${sums[2][0]}  Tether Manage 1.2.3.exe`);
  assert.equal(builds().length, 6);
  assert.deepEqual(record(a, root), sums, "the same files again");
  assert.equal(builds().length, 6);

  assert.throws(() => record(build("b"), root), new RegExp(`already built from the same source \\(${first}\\)`));
  commit("docs/a.md", "b");
  assert.throws(() => record(build("c"), root), /already built from the same source/, "only a text changed");
  const second = commit("apps/desktop/x.rs", "fix");
  const d = build("d");
  record(d, root);
  assert.equal(builds().length, 12);
  assert.ok(builds().slice(6).every((l) => l.startsWith(`1.2.3  ${second}  `)));
  record(a, root);
  record(d, root);
  assert.equal(builds().length, 12);
  assert.throws(() => record(build("e"), root), /already built/);
  // Setup of another build: not the files that were written down.
  writeFileSync(join(d, "w/Tether_1.2.3_x64-setup.exe"), "built again");
  assert.throws(() => record(d, root), /already built/);

  const none = "0".repeat(40);
  for (const [o, why] of [[{ manage: first }, /TetherQS is built from .* Tether Manage from/], [{ v: "1.2.4" }, /are 1\.2\.4, but their source .* desktop\/package\.json 1\.2\.3/], [{ quick: none }, new RegExp(none)], [{ quick: "main" }, /names no source commit/]]) {
    const dir = build("f", o);
    assert.throws(() => record(dir, root), why);
    rmSync(dir, { recursive: true });
  }
  const g = build("g");
  copyFileSync(join(g, "w/TetherQS-1.2.3.exe"), join(g, "m/TetherQS-1.2.3.exe"));
  assert.throws(() => record(g, root), /2 files with this name/);
  rmSync(join(g, "w/TetherQS-1.2.3.exe"));
  rmSync(join(g, "m/TetherQS-1.2.3.exe"));
  assert.throws(() => record(g, root), /TetherQS-1\.2\.3\.exe: missing/);
  writeFileSync(join(g, "Tether_1.2.2_x64-setup.exe"), "old");
  assert.throws(() => record(g, root), /files of one version, found setups of: .*1\.2\.2/);
  assert.equal(builds().length, 12, "a refused build leaves no line");
});

test("dist/ gets the scanned bytes, or nothing", (t) => {
  const { root, build } = repo(t);
  const [a, dist] = [build("a"), join(root, "dist")];
  const sums = record(a, root);
  const all = () => (existsSync(dist) ? readdirSync(dist, { recursive: true, withFileTypes: true }).filter((f) => f.isFile()).map((f) => f.name).sort() : []);
  const zip = join(a, "m/TetherQS-1.2.3-universal.zip");
  const good = readFileSync(zip);
  writeFileSync(zip, "changed");
  assert.throws(() => release(sums, dist), /TetherQS-1\.2\.3-universal\.zip changed since it was scanned/);
  writeFileSync(zip, good);
  mkdirSync(join(dist, "macos"), { recursive: true });
  writeFileSync(join(dist, "macos/TetherQS-1.2.3-universal.zip"), "another build");
  assert.throws(() => release(sums, dist), /dist\/macos\/TetherQS-1\.2\.3-universal\.zip is there with other content/);
  assert.deepEqual(all(), ["TetherQS-1.2.3-universal.zip"]);
  rmSync(join(dist, "macos"), { recursive: true });
  // The disk is full or the like: the last file cannot be written.
  mkdirSync(join(dist, "macos/TetherQS-1.2.3-universal.zip.part"), { recursive: true });
  assert.throws(() => release(sums, dist));
  assert.deepEqual(all(), []);
  rmSync(dist, { recursive: true });

  mkdirSync(dist);
  writeFileSync(join(dist, "SHA256SUMS"), `${"1".repeat(64)} *./windows/Tether_1.2.2_x64-setup.exe\n${"2".repeat(64)} *./quick/TetherQS-1.2.3.exe\n`);
  release(sums, dist);
  release(sums, dist);
  assert.equal(all().length, 7);
  const lines = readFileSync(join(dist, "SHA256SUMS"), "utf8").trimEnd().split("\n");
  assert.equal(lines.length, 7);
  for (const l of lines.slice(1)) assert.equal(createHash("sha256").update(readFileSync(join(dist, l.slice(66)))).digest("hex"), l.slice(0, 64));
});

const sh = (file, args, env) => spawnSync("bash", [file, ...args], { encoding: "utf8", env: { ...process.env, ...env } });

test("release.sh: flagged or no result, nothing in dist; the same files pass later", (t) => {
  const { root, build, builds } = repo(t);
  const a = build("with space");
  const run = (scan) => sh(join(root, "scripts/release.sh"), [a], { SCAN: scan });
  for (const code of [1, 2]) {
    const r = run(code);
    assert.equal(r.status, code, r.stderr);
    assert.match(r.stderr, /Nothing was copied to dist\. Do not build again/);
    assert.ok(!existsSync(join(root, "dist")));
  }
  const r = run(0);
  assert.equal(r.status, 0, r.stderr);
  assert.match(r.stdout, /All six files passed and are in dist/);
  assert.equal(readFileSync(join(root, "dist/manage/Tether Manage 1.2.3.exe"), "latin1"), readFileSync(join(a, "Tether Manage 1.2.3.exe"), "latin1"));
  assert.deepEqual([builds().length, readFileSync(join(root, "scanned"), "utf8")], [6, "6\n6\n6\n"]);
  build("with space");
  const again = run(0);
  assert.equal(again.status, 1);
  assert.match(again.stderr, /already built from the same source/);
  assert.equal(readFileSync(join(root, "scanned"), "utf8"), "6\n6\n6\n", "and not scanned");
});

test("release-checks.sh: Defender only reports, the worst result counts", (t) => {
  const dir = temp(t);
  const program = (name, text) => {
    mkdirSync(join(dir, "bin"), { recursive: true });
    writeFileSync(join(dir, "bin", name), `#!/bin/bash\n${text}\n`);
    chmodSync(join(dir, "bin", name), 0o755);
  };
  // Stand-ins for Defender and VirusTotal; the script itself has no switch for tests.
  program("MpCmdRun.exe", `[[ " $* " == *" -DisableRemediation "* ]] || exit 9\ncase "$*" in *bad*) echo "Scanning found 1 threats."; echo "Threat: Test"; echo; exit 2;; esac\necho "Scanning $5 found no threats."`);
  program("cygpath", `echo "$2"`);
  program("python", `exit "$VT"`);
  const text = readFileSync(new URL("release-checks.sh", import.meta.url), "utf8");
  const script = text.replace(/^MP=.*$/m, 'MP="$(dirname "$0")/bin/MpCmdRun.exe"');
  assert.notEqual(script, text);
  writeFileSync(join(dir, "release-checks.sh"), script);
  const [good, bad] = ["good.exe", "bad.exe"].map((f) => (appendFileSync(join(dir, f), f), join(dir, f)));
  const run = (vt, ...files) => sh(join(dir, "release-checks.sh"), files, { VT: vt, PATH: `${join(dir, "bin")}${delimiter}${process.env.PATH}` });
  assert.equal(run(0, good).status, 0, run(0, good).stdout);
  assert.equal(run(1, good).status, 1);
  assert.equal(run(2, good).status, 2);
  const r = run(0, bad, good);
  assert.equal(r.status, 1);
  assert.match(r.stdout, /Threat: Test/);
  assert.ok(existsSync(bad));
  assert.equal(run(0, join(dir, "gone.exe"), bad).status, 2);
  // Another system, or a PC without Defender: no result, so release.sh copies nothing.
  rmSync(join(dir, "bin/MpCmdRun.exe"));
  assert.equal(run(0, good).status, 2);
});

test("collect takes the eight files from the artifacts desktop.yml uploads, or fails", () => {
  const yml = readFileSync(new URL("../.github/workflows/desktop.yml", import.meta.url), "utf8").replaceAll("${{ matrix.target }}", "x86_64-pc-windows-msvc");
  const dir = mkdtempSync(join(tmpdir(), "release-files-"));
  try {
    const src = ["tether-x86_64-pc-windows-msvc/Tether_1.2.3_x64-setup.exe", "tetherqs-x86_64-pc-windows-msvc/TetherQS.exe", "tether-manage/tether-manage.exe",
      ...["Tether_1.2.3_universal.dmg", "Tether_1.2.3_universal.app.tar.gz", "TetherQS-1.2.3-universal.zip"].map((f) => `tether-macos-universal/${f}`), "tether-relay/tether-server.tar.gz",
      "tether-manage-service/tether-manage-server.tar.gz"];
    for (const f of src) {
      assert.ok(yml.includes(`name: ${dirname(f)}`), `desktop.yml uploads ${dirname(f)}`);
      mkdirSync(join(dir, "in", dirname(f)), { recursive: true });
      writeFileSync(join(dir, "in", f), f);
    }
    const sums = collect(join(dir, "in"), join(dir, "out"), "1.2.3");
    assert.equal(readFileSync(join(dir, "out", "SHA256SUMS"), "utf8"), sums);
    const lines = sums.trimEnd().split("\n").map((l) => l.split("  "));
    assert.deepEqual(lines.map(([, f]) => f), ["windows/Tether_1.2.3_x64-setup.exe", "quick/TetherQS-1.2.3.exe", "manage/Tether Manage 1.2.3.exe",
      "macos/Tether_1.2.3_universal.dmg", "macos/Tether_1.2.3_universal.app.tar.gz", "macos/TetherQS-1.2.3-universal.zip", "relay/tether-server-1.2.3-linux-x86_64.tar.gz",
      "manage/tether-manage-server-1.2.3-linux-x86_64.tar.gz"]);
    lines.forEach(([sum, f], i) => {
      assert.equal(readFileSync(join(dir, "out", f), "utf8"), src[i]);
      assert.equal(sum, createHash("sha256").update(src[i]).digest("hex"));
    });
    rmSync(join(dir, "in", src[1]));
    assert.throws(() => collect(join(dir, "in"), join(dir, "out2"), "1.2.3"), /TetherQS\.exe/);
  } finally {
    rmSync(dir, { recursive: true });
  }
});
