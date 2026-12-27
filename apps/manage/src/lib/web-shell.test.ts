// The service build's ipc.ts and web-shell.ts against a scripted service (e2e/service.e2e.mjs has the pages).
import assert from "node:assert/strict";
import { after, beforeEach, test } from "node:test";
import { createServer } from "vite";

type Seen = { path: string; tab: string; active: string; args: any };
type Answer = [number, unknown, Record<string, string>?];
let seen: Seen[] = [];
/** The service's answers, by path; a list is used up one by one. */
let answers: Record<string, (args: any) => Answer | Promise<Answer>> = {};
globalThis.fetch = async (path: any, init: any = {}) => {
  const args = init.body ? JSON.parse(init.body) : undefined;
  seen.push({ path, tab: init.headers?.["X-Tether-Tab"], active: init.headers?.["X-Tether-Active"], args });
  const [status, body, headers] = await (answers[path] ?? (() => [200, null] as [number, unknown]))(args);
  return new Response(JSON.stringify(body), { status, headers });
};
const me = (name: string) => ({ signed_in: true, version: "0.8.0", methods: ["local"], person: { name, roles: ["policy-editor"], source: "local", key: `key-${name}` }, idle_s: 900, ends_at: 0, renew_at: null, warning: null });
const ended: [number, unknown] = [401, { error: "Your session has ended.", ended: true }];
const cmds = () => seen.filter((s) => s.path.startsWith("/api/cmd/"));
const tick = () => new Promise((r) => setTimeout(r, 20));

// Through Vite, as the build does it: the imports of Tauri must end in web-shell.ts.
const vite = await createServer({ mode: "service", configFile: "vite.config.ts", server: { middlewareMode: true, ws: false }, appType: "custom", logLevel: "error" });
after(() => vite.close());
const ipc = await vite.ssrLoadModule("/src/lib/ipc.ts");
const shell = await vite.ssrLoadModule("/src/lib/web-shell.ts");
const signIn = async (name: string) => {
  answers["/api/signin"] = () => [200, me(name)];
  await shell.signIn(name, "p", "1");
};
beforeEach(async () => {
  answers = {};
  await signIn("anna");
  seen = [];
});

test("a command is a POST with the arguments, the tab and whether somebody is there", async () => {
  answers["/api/cmd/policy_diff"] = () => [200, [{ text: "x" }]];
  assert.equal(ipc.SERVICE && ipc.inTauri, true);
  assert.deepEqual(await ipc.invoke("policy_diff", { from: null, to: { a: 1 } }), [{ text: "x" }]);
  await ipc.invoke("features");
  const [a, b] = cmds();
  assert.deepEqual(a.args, { from: null, to: { a: 1 } });
  assert.deepEqual(b.args, {});
  assert.match(a.tab, /^[0-9a-f]{32}$/);
  assert.equal(a.tab, b.tab);
  assert.equal(b.active, "0");
});

test("the service's error text and code reach the page", async () => {
  answers["/api/cmd/policy_save_draft"] = () => [409, { error: "Changed in another tab. Load it again.", code: "tab" }];
  await assert.rejects(ipc.invoke("policy_save_draft", {}), (e: any) => e.message === "Changed in another tab. Load it again." && e.code === "tab");
  globalThis.fetch = ((f) => async (...a: any[]) => (a[0] === "/api/cmd/state" ? new Response("<html>Bad gateway", { status: 502 }) : f(a[0], a[1])))(globalThis.fetch) as any;
  await assert.rejects(ipc.invoke("state"), /does not answer \(HTTP 502\)/);
});

test("a request refused at the end of the session is sent again after the sign-in", async () => {
  answers["/api/cmd/proposal_put"] = () => ended;
  const sent = ipc.invoke("proposal_put", { note: "typed" });
  await tick();
  assert.equal(shell.current().live, false);
  assert.equal(shell.current().person.name, "anna");
  // Nothing goes out while nobody is signed in.
  const later = ipc.invoke("policy_live");
  await tick();
  assert.equal(cmds().length, 1);
  answers["/api/cmd/proposal_put"] = () => [200, "stored"];
  await signIn("anna");
  assert.equal(await sent, "stored");
  await later;
  assert.deepEqual(cmds().filter((c) => c.path.endsWith("proposal_put")).map((c) => c.args), [{ note: "typed" }, { note: "typed" }]);
});

test("why the session ended: from a refused request, from the service, and gone after the sign-in", async () => {
  answers["/api/cmd/features"] = () => [401, { error: "Removed.", ended: true }];
  void ipc.invoke("features");
  await tick();
  assert.equal(shell.current().why, "Removed.");
  answers["/api/cmd/features"] = () => [200, null];
  await signIn("anna");
  assert.equal(shell.current().why, null);
  answers["/api/me"] = () => [200, { signed_in: false, version: "0.8.0", why: "Too old." }];
  await shell.refresh();
  assert.deepEqual([shell.current().live, shell.current().why], [false, "Too old."]);
});

test("the end of a long sign-in is counted from now, whatever this PC's clock says", async (t) => {
  t.mock.timers.enable({ apis: ["Date"], now: 86_400_000 });
  const ending = async (ends_in: number) => {
    answers["/api/me"] = () => [200, { ...me("anna"), ends_at: 1_795_000_000, ends_in }];
    await shell.refresh();
    return shell.current().ending;
  };
  assert.deepEqual([await ending(3600), await ending(100)], [null, "longest"]);
});

test("what one person left unsent never goes out under another name", async () => {
  answers["/api/cmd/policy_save_draft"] = () => ended;
  for (const n of [1, 2]) void ipc.invoke("policy_save_draft", { n });
  await tick();
  answers["/api/cmd/policy_save_draft"] = () => [200, null];
  await signIn("ben");
  await tick();
  assert.equal(cmds().length, 1);
  // And does not hold up the drafts of the next one.
  await ipc.invoke("policy_save_draft", { n: 3 });
  assert.deepEqual(cmds().map((c) => c.args.n), [1, 3]);
});

test("drafts are saved in the order they were typed", async () => {
  const done: number[] = [];
  answers["/api/cmd/policy_save_draft"] = async (a) => (await new Promise((r) => setTimeout(r, a.n === 1 ? 60 : 1)), done.push(a.n), [200, null]);
  await Promise.all([1, 2, 3].map((n) => ipc.invoke("policy_save_draft", { n })));
  assert.deepEqual(done, [1, 2, 3]);
});

test("a busy service is asked again", async () => {
  let n = 0;
  answers["/api/cmd/team_activity"] = () => (n++ ? [200, "read"] : [503, { error: "Busy.", code: "busy" }]);
  const read = ipc.invoke("team_activity");
  await tick();
  assert.equal(shell.current().waiting, 1);
  assert.equal(await read, "read");
  assert.equal(shell.current().waiting, 0);
});

test("signed out: nothing is sent, and the person is forgotten", async () => {
  await ipc.invoke("signin_out");
  assert.equal(shell.current().person, null);
  await assert.rejects(ipc.invoke("state"), /Sign in first/);
  assert.deepEqual(seen.map((s) => s.path), ["/api/signout"]);
});

const save = (n: number) => ipc.invoke("policy_save_draft", { n }).catch(() => {});
const paths = () => seen.map((s) => s.path.split("/").at(-1));
let questions: string[] = [];
const reply = (yes: boolean) => {
  questions = [];
  (globalThis as any).confirm = (q: string) => (questions.push(q), yes);
};

test("a sign-out waits for the drafts on their way", async () => {
  reply(false);
  answers["/api/cmd/policy_save_draft"] = async () => (await new Promise((r) => setTimeout(r, 40)), [200, null]);
  for (const n of [1, 2, 3]) void save(n);
  await ipc.invoke("signin_out");
  assert.deepEqual(paths(), ["policy_save_draft", "policy_save_draft", "policy_save_draft", "signout"]);
  assert.deepEqual(questions, []);
});

test("a sign-out asks when the last draft could not be saved", async () => {
  answers["/api/cmd/policy_save_draft"] = () => [503, { error: "No.", code: "audit" }];
  await save(1);
  reply(false);
  await ipc.invoke("signin_out");
  assert.equal(questions.length, 1);
  assert.equal(shell.current().person.name, "anna");
  assert.ok(!paths().includes("signout"));
  // Loaded again: nothing is left to lose.
  await ipc.invoke("policy_draft", { live: false });
  await ipc.invoke("signin_out");
  assert.equal(questions.length, 1);
  assert.equal(shell.current().person, null);
});

test("a sign-out does not wait for ever", async (t) => {
  answers["/api/cmd/policy_save_draft"] = () => new Promise(() => {});
  void save(1);
  reply(true);
  t.mock.timers.enable({ apis: ["setTimeout"] });
  const out = ipc.invoke("signin_out");
  t.mock.timers.tick(5000);
  await out;
  assert.equal(questions.length, 1);
  assert.equal(shell.current().person, null);
});

test("a support file is only saved when it is the one on the page", async () => {
  answers["/api/cmd/diag_zip"] = () => [200, "opened later", { "Content-Disposition": 'attachment; filename="diagnostics-B.zip"' }];
  await assert.rejects(ipc.invoke("diag_save", { path: "a.zip", ticket: "A", relay: "r" }), /another upload was opened/);
  assert.deepEqual(cmds().map((c) => c.args), [{ ticket: "A", relay: "r" }, {}]);
});
