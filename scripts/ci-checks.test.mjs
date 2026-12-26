import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { areas, verdict } from "./ci-checks.mjs";

const on = (...files) => Object.entries(areas(files)).filter(([, v]) => v).map(([a]) => a).join(" ");

test("only the jobs that read a changed file run", () => {
  assert.equal(on("docs/api.md", "README.md", "apps/desktop/README.md"), "");
  assert.equal(on("apps/desktop/src/lib/ipc.ts"), "desktop ui");
  assert.equal(on("apps/manage/src-tauri/src/main.rs"), "manage");
  assert.equal(on("deploy/helm/tether-relay/values.yaml"), "server");
  assert.equal(on("server/hbbs.txt"), "server");
  // Read across folders.
  assert.equal(on("server/manage/install.sh"), "manage server");
  assert.equal(on("server/api/src/teamaudit.rs"), "manage server");
  assert.equal(on("docs/policy.md"), "desktop");
  assert.equal(on("docs/examples/download-template.html"), "ui");
  assert.equal(on("apps/manage/src-tauri/src/keys.rs"), "manage server");
  assert.equal(on("apps/desktop/src-tauri/src/oidc.rs"), "desktop manage");
  assert.equal(on("apps/desktop/src-tauri/src/proxy.rs"), "desktop manage");
  assert.equal(on("crates/tether-trust/src/lib.rs"), "desktop manage server");
  assert.equal(on("server/api/src/teamaudit.rs"), "manage server");
});

test("a file no rule knows runs everything", () => {
  for (const f of [".github/workflows/checks.yml", "scripts/bootstrap.sh", "new/thing.rs", ".gitattributes"]) assert.equal(on("docs/api.md", f), "desktop manage server ui", f);
});

const changes = (o) => ({ result: "success", outputs: { desktop: "true", manage: "true", server: "true", ui: "true", ...o } });

test("the summary passes only when every job passed or had nothing to check", () => {
  assert.deepEqual(verdict({ changes: changes(), desktop: { result: "success" } }), []);
  assert.deepEqual(verdict({ changes: changes({ desktop: "false" }), desktop: { result: "skipped" } }), []);
  // A second job of an area (manage-service) goes by the same area.
  assert.deepEqual(verdict({ changes: changes({ manage: "false" }), "manage-service": { result: "skipped" } }), []);
  assert.deepEqual(verdict({ changes: changes(), "manage-service": { result: "skipped" } }), ["manage-service: skipped"]);
  for (const result of ["failure", "cancelled", "skipped"]) assert.deepEqual(verdict({ changes: changes(), desktop: { result } }), [`desktop: ${result}`]);
  // Not run is no excuse for a failure, and without `changes` nothing says why a job was skipped.
  assert.deepEqual(verdict({ changes: changes({ desktop: "false" }), desktop: { result: "failure" } }), ["desktop: failure"]);
  assert.deepEqual(verdict({ changes: { result: "failure", outputs: { desktop: "false" } }, desktop: { result: "skipped" } }), ["changes: failure", "desktop: skipped"]);
  assert.deepEqual(verdict({ desktop: { result: "skipped" } }), ["desktop: skipped"]);
});

test("the workflow has a job for each area, and the summary needs every job", () => {
  const yml = readFileSync(new URL("../.github/workflows/checks.yml", import.meta.url), "utf8");
  const jobs = [...yml.slice(yml.search(/^jobs:/m)).matchAll(/^  ([\w-]+):/gm)].map((m) => m[1]);
  const needs = yml.match(/^  checks:[^]*?needs: \[(.*)\]/m)[1].split(", ");
  assert.deepEqual(needs.toSorted(), jobs.filter((j) => j !== "checks").toSorted());
  for (const a of Object.keys(areas([]))) assert.ok(jobs.includes(a) && yml.includes(`${a}: \${{ steps.areas.outputs.${a} }}`), a);
});

test("the server scripts of the install guides can be run as ./install.sh, also from the packed bundle", () => {
  const files = ["server/backup.sh", "server/install.sh", "server/manage/backup.sh", "server/manage/install.sh", "server/rotate-key.sh"];
  const listed = execFileSync("git", ["ls-files", "-s", ...files], { cwd: new URL("..", import.meta.url), encoding: "utf8" }).trim().split("\n");
  assert.deepEqual(listed.map((l) => `${l.slice(0, 6)} ${l.split("\t")[1]}`), files.map((f) => `100755 ${f}`));
});

test("no run loses a push's changes: only pull requests are compared, and only they replace a run", () => {
  const yml = readFileSync(new URL("../.github/workflows/checks.yml", import.meta.url), "utf8");
  assert.ok(yml.includes("group: checks-${{ github.event_name == 'pull_request' && github.ref || github.run_id }}"));
  assert.ok(yml.includes('if [ "$GITHUB_EVENT_NAME" = pull_request ]; then git diff --name-only --no-renames HEAD^1 HEAD; else echo everything; fi'));
  assert.ok(!yml.includes("github.event.before"));
});

test("only a pull request builds with test values when the secrets are missing", () => {
  const yml = readFileSync(new URL("../.github/workflows/desktop.yml", import.meta.url), "utf8");
  const value = (name) => yml.match(new RegExp(`^  ${name}: \\$\\{\\{ secrets\\.${name} \\|\\| github\\.event_name == 'pull_request' && '([^']+)' \\|\\| '' \\}\\}`, "m"))?.[1];
  assert.equal(value("TETHER_SERVER"), "relay.example.com");
  for (const name of ["TETHER_PUB_KEY", "TETHER_ADMIN_PUB_KEY"]) assert.equal(Buffer.from(value(name) ?? "", "base64").length, 32, name);
  const updater = Buffer.from(value("TETHER_UPDATER_PUB_KEY") ?? "", "base64").toString().split("\n");
  assert.match(updater[0], /^untrusted comment: /);
  assert.equal(Buffer.from(updater[1], "base64").length, 42); // "Ed", key id, key
});
