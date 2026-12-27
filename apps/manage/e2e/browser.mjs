// What the browser tests of Tether Manage as a service share: service.e2e.mjs against the stand-in,
// service-real.e2e.mjs against the installed program.
import { createRequire } from "node:module";

/** Browsers from apps/desktop (npx playwright-core install). */
export const playwright = createRequire(new URL("../../desktop/package.json", import.meta.url))("playwright-core");

export let failures = 0;
export const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}${!ok && detail ? `  (${detail})` : ""}`);
  if (!ok) failures++;
};
export const until = async (fn, timeout = 10_000) => {
  for (const end = Date.now() + timeout; Date.now() < end; await new Promise((r) => setTimeout(r, 50))) if (await Promise.resolve(fn()).catch(() => false)) return true;
  return false;
};
export const seen = (l) => l.first().waitFor({ timeout: 10_000 }).then(() => true, () => false);

/** `problems`: requests to another host than `origin`, script errors, what the content policy blocks. */
export function watched(browser, origin) {
  const w = {
    problems: [],
    /** The questions the pages asked, and whether the next ones are answered with Cancel. */
    asked: [],
    refuse: false,
    context: async () => {
      const ctx = await browser.newContext({ viewport: { width: 1280, height: 900 }, acceptDownloads: true });
      ctx.setDefaultTimeout(15_000);
      ctx.on("request", (r) => /^(blob:|data:)/.test(r.url()) || new URL(r.url()).origin === origin || w.problems.push(`request to ${r.url()}`));
      // WebKit reports every <select> as an inline style, also one on an empty page: its own inner element.
      // When the list has left the page before the report, that names the document. Chromium and Firefox still see ours.
      await ctx.addInitScript((webkit) => document.addEventListener("securitypolicyviolation", (e) => (e.target.tagName === "SELECT" && !e.target.hasAttribute("style")) || (webkit && e.target === document && e.violatedDirective === "style-src-attr") || console.log(`BLOCKED ${e.violatedDirective} ${e.blockedURI} ${e.target.outerHTML?.slice(0, 100)}`)), browser.browserType().name() === "webkit");
      ctx.on("page", (p) => {
        p.on("pageerror", (e) => w.problems.push(`script error: ${e}`));
        p.on("console", (m) => m.text().startsWith("BLOCKED") && w.problems.push(m.text()));
        p.on("dialog", (d) => (w.asked.push(d.message()), w.refuse ? d.dismiss() : d.accept()));
      });
      return ctx;
    },
  };
  return w;
}

export const button = (p, n) => p.getByRole("button", { name: n, exact: typeof n === "string" });
export const signIn = async (p, who, password, code) => {
  await p.getByRole("textbox", { name: "Name", exact: true }).fill(who);
  await p.getByRole("textbox", { name: "Password", exact: true }).fill(password);
  await p.getByRole("textbox", { name: /^Code/ }).fill(code);
  await button(p, "Sign in").click();
};
export const nav = (p) => p.getByRole("navigation", { name: "Sections" });
export const go = (p, page) => nav(p).getByRole("button", { name: new RegExp(`^${page}( ?\\d+)?$`) }).click();
export const ended = (p) => p.getByRole("dialog", { name: "Your session has ended" });
export const enrol = async (p, password, again, code) => {
  await p.getByRole("textbox", { name: /^Password/ }).fill(password);
  await p.getByRole("textbox", { name: "Repeat password" }).fill(again);
  await p.getByRole("textbox", { name: "Code" }).fill(code);
  await button(p, "Set up the account").click();
};
export const addGroup = async (p, name) => {
  await button(p, "New group").click();
  await p.getByRole("textbox", { name: /^Name / }).fill(name);
  await button(p, "Create").click();
};
export const sheet = (p) => p.getByRole("dialog", { name: /^Propose/ });
/** Clicks `b` and waits for the file: its name and content. */
export const download = async (p, b, read) => {
  const [d] = await Promise.all([p.waitForEvent("download"), b.click()]);
  return [d.suggestedFilename(), read(await d.path())];
};
