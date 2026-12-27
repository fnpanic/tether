// The service build (Tether Manage on a server, opened in a browser): stands in for the parts of
// Tauri the pages use (vite.config.ts points their imports here) and holds the browser session.
// Commands go to the service as POST /api/cmd/<name>. web-shell.test.ts.
import type { Role } from "./roles";

export interface Person {
  name: string;
  roles: Role[];
  source: string;
  /** Fingerprint of the person's key. */
  key: string;
}
interface Me {
  signed_in: boolean;
  version: string;
  person?: Person;
  idle_s?: number;
  /** Seconds until the sign-in is too old: a time of day would need this PC's clock to be right. */
  ends_in?: number;
  /** Why the session of this browser ended. */
  why?: string;
  warning?: string | null;
}
export interface Session {
  /** Who works here; stays after the session ended, until somebody else signs in. */
  person: Person | null;
  /** The service accepts requests of `person` now. */
  live: boolean;
  /** Why not, when the service ended it. */
  why: string | null;
  /** The service answered once. */
  ready: boolean;
  /** Why it did not answer. */
  error: string | null;
  version: string;
  /** Seconds without use after which the session ends. */
  idle: number;
  /** Why the session ends within the next minutes. */
  ending: "idle" | "longest" | null;
  /** The service's own warning (audit log, isolation), for every page. */
  warning: string | null;
  /** Requests that wait because the service does one of their kind at a time. */
  waiting: number;
}

let session: Session = { person: null, live: false, why: null, ready: false, error: null, version: "", idle: 0, ending: null, warning: null, waiting: 0 };
const watchers = new Set<() => void>();
export const current = () => session;
export function watch(f: () => void) {
  watchers.add(f);
  return () => void watchers.delete(f);
}
const set = (s: Partial<Session>) => {
  session = { ...session, ...s };
  for (const f of [...watchers]) f();
};

/** A new one for every page load: the service lets only the tab that last loaded the draft save it. */
const TAB = [...crypto.getRandomValues(new Uint8Array(16))].map((b) => b.toString(16).padStart(2, "0")).join("");
/** Keyboard or pointer used since the last command. */
let used = true;
/** When the service last heard of use, in any tab; when it ends the session in any case. */
let heard = Date.now();
let endsAt = 0;
/** How long before its end a session says so; looked at once a minute. */
const ENDING_MS = 150_000;
function ending(): Session["ending"] {
  const now = Date.now();
  if (endsAt && now > endsAt - ENDING_MS) return "longest";
  return session.idle && now > heard + session.idle * 1000 - ENDING_MS ? "idle" : null;
}
const inUse = () => {
  heard = Date.now();
  if (session.ending === "idle") set({ ending: null });
};
/** The browser's other tabs share the cookie: they ask again who is signed in. */
let others: BroadcastChannel | null = null;
/** The wait before a busy service is asked again. */
const BUSY_MS = 2000;

async function request(path: string, init: RequestInit): Promise<Response> {
  let r: Response;
  try {
    r = await fetch(path, { redirect: "error", ...init });
  } catch {
    throw new Error("The service does not answer. Check your network connection, then try again.");
  }
  if (r.ok) return r;
  const e = await r.json().catch(() => null);
  throw Object.assign(new Error(typeof e?.error === "string" ? e.error : `The service does not answer (HTTP ${r.status}). Try again in a moment.`), { status: r.status, code: e?.code, key: e?.key });
}
const post = (path: string, body: unknown, headers = {}) => request(path, { method: "POST", headers: { "Content-Type": "application/json", ...headers }, body: JSON.stringify(body) });

// ---- the session

/** Policy drafts are saved in the order they were typed. */
let inOrder: Promise<unknown> = Promise.resolve();
/** The page has a policy draft the service does not have. */
let unsaved = false;
/** How long a sign-out waits for drafts on their way. */
const SAVE_MS = 5000;

function dropDrafts() {
  inOrder = Promise.resolve();
  unsaved = false;
}

// Only the newest answer counts: one from before a sign-in must not end the session.
let asked = 0;
function adopt(me: Me) {
  const person = me.signed_in && me.person ? me.person : session.person;
  // What the person before still had to save stays unsent.
  if (person?.key !== session.person?.key) dropDrafts();
  endsAt = me.ends_in ? Date.now() + me.ends_in * 1000 : 0;
  set({ person, live: me.signed_in && !!me.person, why: me.signed_in ? null : (me.why ?? session.why), ready: true, error: null, version: me.version, idle: me.idle_s ?? session.idle, warning: me.signed_in ? (me.warning ?? null) : null });
  set({ ending: session.live ? ending() : null });
}

/** Asks the service who is signed in. */
export async function refresh() {
  const n = ++asked;
  try {
    const me: Me = await (await request("/api/me", {})).json();
    if (n === asked) adopt(me);
  } catch (e: any) {
    if (n === asked) set({ error: e.message });
  }
}

export async function signIn(name: string, password: string, code: string) {
  const me: Me = await (await post("/api/signin", { name, password, code })).json();
  asked++;
  heard = Date.now();
  adopt(me);
  others?.postMessage(null);
}

async function signOut() {
  await Promise.race([inOrder.catch(() => {}), new Promise((r) => setTimeout(r, SAVE_MS))]);
  if (unsaved && !(await ask("Your last changes to the policy draft are not saved. Sign out anyway? They are lost then.", { title: "Sign out" }))) return;
  await post("/api/signout", {});
  asked++;
  dropDrafts();
  set({ person: null, live: false, warning: null });
  others?.postMessage(null);
}

/** Runs while the page is open: notes use, and asks once a minute whether the session goes on. */
export function start() {
  const use = () => {
    used = true;
    if (session.ending === "idle") inUse(), void invoke("features").catch(() => {});
  };
  const events = ["pointerdown", "pointermove", "wheel", "keydown"];
  for (const e of events) addEventListener(e, use, { capture: true, passive: true });
  others = new BroadcastChannel("tether-manage");
  // Not a request until it is known who this tab now works as.
  others.onmessage = (m) => (m.data === "used" ? inUse() : (set({ live: false }), void refresh()));
  const timer = setInterval(async () => {
    // Reading or typing without a request counts as use too.
    if (session.live && used) await invoke("features").catch(() => {});
    await refresh();
  }, 60_000);
  void refresh();
  return () => {
    for (const e of events) removeEventListener(e, use, { capture: true });
    others?.close();
    clearInterval(timer);
  };
}

/** Resolves once `key` is signed in. Never when somebody else is: that person's page is new, and
 *  nothing begun before may run under their name. */
const signedIn = (key: string) =>
  new Promise<void>((ok) => {
    const check = () => {
      if (session.person?.key === key && !session.live) return;
      off();
      if (session.person?.key === key) ok();
    };
    const off = watch(check);
    check();
  });

/** One command. A request refused because the session ended was not carried out: it waits for the
 *  sign-in on top of the page and is then sent again, so nothing typed is lost. */
async function command(cmd: string, args: unknown, key: string): Promise<Response> {
  for (let busy = 0; ; ) {
    await signedIn(key);
    const active = used ? "1" : "0";
    used = false;
    const n = asked;
    try {
      const r = await post(`/api/cmd/${cmd}`, args, { "X-Tether-Tab": TAB, "X-Tether-Active": active });
      if (active === "1") inUse(), others?.postMessage("used");
      return r;
    } catch (e: any) {
      if (e.status === 401) {
        // An answer from before a new sign-in does not end that one.
        if (n === asked) set({ live: false, why: e.message });
      } else if (e.code === "busy" && busy++ < 30) {
        set({ waiting: session.waiting + 1 });
        await new Promise((r) => setTimeout(r, BUSY_MS));
        set({ waiting: session.waiting - 1 });
      } else {
        // The warning for every page comes with the session.
        if (e.code === "audit") void refresh();
        throw e;
      }
    }
  }
}

// ---- in place of @tauri-apps/api

/** What the exe does with files on the PC: here it is a download, or done in the browser. */
const LOCAL: Record<string, (args: any) => Promise<unknown>> = {
  signin_out: signOut,
  text_save: async ({ path, text }) => download(new Blob([text], { type: "text/csv;charset=utf-8" }), path),
  // The service keeps one opened upload per person, for all their tabs: this page's is opened again first.
  diag_save: async ({ path, ticket, relay }) => {
    await invoke("diag_open", { ticket, relay });
    const r = await command("diag_zip", {}, session.person!.key);
    // Another tab's the service refuses; one opened in this tab meanwhile it names.
    if (!r.headers.get("Content-Disposition")?.includes(`-${ticket}.zip`)) throw new Error("Not saved: another upload was opened in the meantime. Try again.");
    download(await r.blob(), path);
  },
  file_hashes: ({ paths }) => Promise.all((paths as string[]).map(hash)),
};

export async function invoke<T>(cmd: string, args: Record<string, unknown> = {}): Promise<T> {
  if (LOCAL[cmd]) return (await LOCAL[cmd](args)) as T;
  if (!session.person) throw new Error("Sign in first.");
  const key = session.person.key;
  const run = async () => (await command(cmd, args, key)).json();
  if (cmd !== "policy_draft" && cmd !== "policy_save_draft") return run();
  const mine = inOrder.then(run, run);
  inOrder = mine;
  if (cmd === "policy_save_draft") unsaved = true;
  mine.then(() => void (mine === inOrder && (unsaved = false)), () => {});
  return mine;
}

/** Progress events: only of commands the service does not offer. */
export const listen = async (_event: string, _cb: unknown) => () => {};

// ---- in place of @tauri-apps/plugin-dialog

export const ask = async (message: string, o?: { title?: string }) => confirm([o?.title, message].filter(Boolean).join("\n\n"));

/** The name of a download; the browser asks where to, or takes its download folder. */
export const save = async (o: { defaultPath: string }) => o.defaultPath;

const picked = new Map<string, File>();
/** The file picker: the names of the chosen files, whose content stays in the browser. */
export const open = (o?: { multiple?: boolean }) =>
  new Promise<string[] | null>((ok) => {
    const input = Object.assign(document.createElement("input"), { type: "file", multiple: !!o?.multiple });
    input.onchange = () => {
      const files = [...(input.files ?? [])];
      for (const f of files) picked.set(f.name, f);
      ok(files.map((f) => f.name));
    };
    input.oncancel = () => ok(null);
    input.click();
  });

async function hash(name: string) {
  const d = new Uint8Array(await crypto.subtle.digest("SHA-256", await picked.get(name)!.arrayBuffer()));
  return { name, sha256: [...d].map((b) => b.toString(16).padStart(2, "0")).join("") };
}

function download(blob: Blob, name: string) {
  const a = Object.assign(document.createElement("a"), { href: URL.createObjectURL(blob), download: name });
  a.click();
  setTimeout(() => URL.revokeObjectURL(a.href), 60_000);
}

// ---- setting up an account (/enrol#<token>)

export const enrolBegin = async (token: string): Promise<{ name: string; secret: string; otpauth: string }> => (await post("/api/enrol/begin", { token })).json();
export const enrolFinish = async (token: string, password: string, code: string): Promise<{ name: string; key: string; fingerprint: string }> => (await post("/api/enrol/finish", { token, password, code })).json();
