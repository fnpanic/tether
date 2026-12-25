// The start of scripts/test-version-skew.sh, offline (Git Bash on Windows). Run: node --test scripts/version-skew.test.mjs
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";
import { fileURLToPath, pathToFileURL } from "node:url";

test("a fork without tags takes the last release from the original repository", () => {
  const dir = mkdtempSync(join(tmpdir(), "version-skew-"));
  try {
    const script = fileURLToPath(new URL("./test-version-skew.sh", import.meta.url));
    const tag = readFileSync(script, "utf8").match(/^OLD_TAG=(\S+)/m)[1];
    const git = (...args) => execFileSync("git", ["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false", "-C", dir, ...args]);
    const url = (name) => pathToFileURL(join(dir, name)).href;
    git("init", "-q", "original");
    mkdirSync(join(dir, "original", "scripts"));
    // Stands for the released version's build: getting here means that its code was fetched.
    writeFileSync(join(dir, "original", "scripts", "bootstrap.sh"), "echo released code; exit 7\n");
    git("-C", "original", "add", ".");
    git("-C", "original", "commit", "-qm", "release");
    git("clone", "-q", "--bare", "--no-tags", url("original"), "fork");
    git("-C", "original", "tag", tag);
    git("clone", "-q", "--depth", "1", url("fork"), "checkout");
    copyFileSync(script, join(dir, "checkout", "scripts", "test-version-skew.sh"));
    mkdirSync(join(dir, "new"));
    const env = { ...process.env, GIT_CONFIG_COUNT: "1", GIT_CONFIG_KEY_0: `url.${url("original")}.insteadOf`, GIT_CONFIG_VALUE_0: "https://github.com/fnpanic/tether" };
    const run = spawnSync("bash", ["checkout/scripts/test-version-skew.sh", "new", "old"], { cwd: dir, env, encoding: "utf8" });
    assert.equal(run.status, 7, run.stderr);
    assert.match(run.stdout, /released code/);
  } finally {
    rmSync(dir, { recursive: true, force: true, maxRetries: 3 });
  }
});
