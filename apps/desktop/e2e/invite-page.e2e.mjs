// The invitation page of the relay (server/api/src/invite.html) in a headless browser, with a stand-in for the
// relay's /api/invite/state: languages, the download's name, Mac, phone, used and unknown
// invitations, and that the code leaves the browser only in the POST body.
//
//   node e2e/invite-page.e2e.mjs [chromium|webkit]
import { readFileSync } from "node:fs";
import { createServer } from "node:http";
import { resolve } from "node:path";
import { chromium, webkit } from "playwright-core";

const engines = process.argv[2] ? [process.argv[2]] : ["chromium", "webkit"];
const CODE = "K7Q2-M9XD-4HPB";
const WIN = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36";
const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Safari/605.1.15";
const PHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.0 Mobile/15E148 Safari/604.1";
let failures = 0;
const check = (what, ok, detail = "") => {
  console.log(`${ok ? "PASS" : "FAIL"} ${what}${detail ? `  (${detail})` : ""}`);
  if (!ok) failures++;
};

const html = readFileSync(resolve(import.meta.dirname, "../../../server/api/src/invite.html"), "utf8")
  .replaceAll("{{nonce}}", "n1")
  .replaceAll("{{win}}", "/download/stable/customer/windows-x86_64/TetherQS-0.7.1.exe")
  .replaceAll("{{mac}}", "/download/stable/customer/darwin-universal/TetherQS-0.7.1-universal.zip")
  .replaceAll("{{title}}", "Example Support");
let state = "open";
let seen = [];
const server = createServer((q, r) => {
  let body = "";
  q.on("data", (d) => (body += d)).on("end", () => {
    seen.push({ url: q.url, body, referer: q.headers.referer });
    if (q.url === "/q/i") return r.writeHead(200, { "Content-Type": "text/html; charset=utf-8", "Referrer-Policy": "no-referrer", "Content-Security-Policy": "default-src 'none'; script-src 'nonce-n1'; style-src 'nonce-n1'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'" }).end(html);
    if (q.url.startsWith("/download/")) return r.writeHead(200, { "Content-Type": "application/octet-stream" }).end("MZ");
    if (q.url !== "/api/invite/state") return r.writeHead(404).end();
    if (state === "404" || state === "429") return r.writeHead(Number(state)).end();
    r.writeHead(200, { "Content-Type": "application/json" }).end(JSON.stringify({ state }));
  });
});
await new Promise((ok) => server.listen(0, "127.0.0.1", ok));
const base = `http://127.0.0.1:${server.address().port}/q/i`;

async function run(name) {
  const browser = await { chromium, webkit }[name].launch();
  const open = async (userAgent, locale, st, hash = CODE) => {
    state = st;
    seen = [];
    const p = await (await browser.newContext({ userAgent, locale, acceptDownloads: true })).newPage();
    p.errors = [];
    p.on("pageerror", (e) => p.errors.push(String(e)));
    p.on("console", (m) => m.type() === "error" && /Content Security/.test(m.text()) && p.errors.push(m.text()));
    await p.goto(`${base}#${hash}`);
    await p.waitForFunction(() => !/…$/.test(document.getElementById("message").textContent));
    return p;
  };
  const tag = (s) => `[${name}] ${s}`;
  const text = (p) => p.locator("body").innerText();

  let p = await open(WIN, "en-US", "open");
  check(tag("Windows: download and code"), (await p.getByRole("link", { name: "Download TetherQS for Windows" }).isVisible()) && (await text(p)).includes(CODE));
  const [d] = await Promise.all([p.waitForEvent("download"), p.getByRole("link", { name: "Download TetherQS for Windows" }).click()]);
  check(tag("the saved file is named after the code"), d.suggestedFilename() === `TetherQS-${CODE}.exe`, d.suggestedFilename());
  check(tag("the code is in the POST body only"), seen.filter((s) => s.body.includes("K7Q2")).length === 1 && !seen.some((s) => s.url.includes("K7Q2") || s.referer), JSON.stringify(seen));
  check(tag("no error, nothing against the page's own CSP"), p.errors.length === 0, p.errors.join(" | "));

  p = await open(WIN, "de-DE", "open");
  check(tag("German"), (await text(p)).includes("Ihr Techniker möchte Ihnen") || (await p.evaluate(() => document.documentElement.lang)) === "de");
  p = await open(MAC, "en-US", "open");
  check(tag("Mac: the published zip and the code to type"), (await p.getByRole("link", { name: "Download TetherQS for Mac" }).getAttribute("href")).endsWith("-universal.zip") && (await text(p)).includes("I have an invitation code"));
  p = await open(PHONE, "en-US", "open");
  check(tag("phone: only the hint, nothing asked"), (await text(p)).includes("Open this link on the computer that needs help.") && !(await p.locator("#open").isVisible()) && !seen.some((s) => s.url.startsWith("/api/")));
  for (const [st, words] of [["used", "already been used"], ["404", "not valid or has expired"], ["429", "Too many requests"]]) {
    p = await open(WIN, "en-US", st);
    check(tag(`${st}: says so, no download`), (await text(p)).includes(words) && !(await p.locator("#open").isVisible()));
  }
  p = await open(WIN, "en-US", "open", "K7Q2-M9");
  check(tag("cut-off link: asks for the code"), (await text(p)).includes("This link is incomplete"));
  await browser.close();
}

try {
  for (const e of engines) await run(e);
} catch (e) {
  console.error(e);
  failures++;
} finally {
  server.close();
}
console.log(failures ? `${failures} FAILED` : "all passed");
process.exit(failures ? 1 : 0);
