import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { collect, problems, versions } from "./release-files.mjs";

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
  assert.equal(Object.keys(versions()).length, 9);
  assert.deepEqual(problems(set, versions()), []);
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
