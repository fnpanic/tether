import ts from "typescript";
import { afterEach, expect, it, vi } from "vitest";
import { TEXTS } from "./lang";

const names = (s: string) => (s.match(/\{\w+\}/g) ?? []).sort();
// The same word in both languages.
const SAME = ["cm.tab.chat", "chat", "sharpen.auto", "stat.sharpen.auto", "health.ok", "software", "software.no", "software.name", "software.version",
  "hosts", "status.offline", "diag.system", "set.system", "tags", "team", "hosts.online", "hosts.org", "hosts.online.n", "detail.hostname", "rules.tag", "export.format", "add.name", "add.tags", "color.orange"];

/** The modules as a window with this address loads them. */
async function load(hash: string) {
  vi.stubGlobal("location", { hash });
  vi.resetModules();
  return { ...(await import("./lang")), ...(await import("./policy")), ...(await import("./hosts/software")), ...(await import("./cm")), ...(await import("./agent")), ...(await import("./reconnect")) };
}
afterEach(() => vi.unstubAllGlobals());

it("every text exists in both languages, with the same placeholders", () => {
  for (const [key, { en, de }] of Object.entries(TEXTS)) {
    expect(en.trim() && de.trim(), key).toBeTruthy();
    expect(names(de), key).toEqual(names(en));
    expect((en as string) === de, `${key}: ${de}`).toBe(SAME.includes(key));
  }
});

it("only a window opened with lang=de is German", async () => {
  for (const hash of ["", "#/", "#/cm", "#/session/x?peer=1&lang=en"]) expect((await load(hash)).lang, hash).toBe("en");
  for (const hash of ["#/?lang=de", "#/cm?lang=de", "#/session/x?peer=1&conn=file-transfer&lang=de"]) expect((await load(hash)).lang, hash).toBe("de");
});

it("German window: a known sentence from Rust is translated, anything else stays as it came", async () => {
  const w = await load("#/cm?lang=de");
  expect(w.fromCore("Connection not allowed")).toBe("Verbindung nicht erlaubt");
  expect(w.fromCore("Our own text: Connection not allowed")).toBe("Our own text: Connection not allowed");
  expect(w.fromCore("The server answered 500: a $& {code}")).toBe("Der Server hat mit 500 geantwortet: a $& {code}");
  // What stands for a placeholder can be a known sentence too.
  expect(w.fromCore("Not all files were pasted. Not copied: a.txt")).toBe("Es wurden nicht alle Dateien eingefügt. Nicht kopiert: a.txt");
  for (const e of ["locked: Your organisation does not allow this.", "locked:chat: Your organisation does not allow this."]) expect(w.errorText(e)).toBe("Ihre Organisation erlaubt das nicht.");
  expect(w.errorText("offline: timeout")).toBe("Der Server ist nicht erreichbar: timeout");
});

it("German window: a state prefix from Rust does not keep the sentence English", async () => {
  const w = await load("#/?lang=de");
  // As update.rs and team.rs send them.
  const said = {
    "busy: The update installs when the session ends.": "Das Update wird installiert, wenn die Sitzung endet.",
    "expired: Your sign-in has ended. Sign in again.": "Ihre Anmeldung ist abgelaufen. Melden Sie sich noch einmal an.",
    "not-member: This app is not in your organisation's team. Send its key to your administrator.": "Diese App gehört nicht zum Team Ihrer Organisation. Senden Sie ihren Schlüssel an Ihren Administrator.",
    "unsupported: The server does not offer team access yet.": "Der Server bietet noch keinen Team-Zugang.",
    "off: Health reporting is switched off on this server.": "Zustandsberichte sind auf diesem Server ausgeschaltet.",
  };
  for (const [e, de] of Object.entries(said)) expect(w.errorText(e)).toBe(de);
  // Software.tsx looks for these two.
  for (const e of ["none: No software list on the server.", "too-large: The software list is too large to show."]) expect(w.errorText(e)).toBe(e);
  // The software search's line for a failure without words of its own.
  for (const [e, de] of [["Too many requests; try again in a minute.", "Zu viele Anfragen; versuchen Sie es in einer Minute noch einmal."], ["expired: Your sign-in has ended. Sign in again.", said["expired: Your sign-in has ended. Sign in again."]]]) {
    const terms = [{ q: "firefox", v: "" }];
    const res = await w.runSoftware(terms, ["r.example"], () => Promise.reject(e));
    expect(w.chipLines(terms, res, [], ["r.example"])).toContain(`r.example: ${de}`);
  }
});

it("German window: one of a thing reads as one", async () => {
  const w = await load("#/?lang=de");
  expect(w.count("invite.off.open", 1)).toBe("1 Ihrer offenen Einladungen ließ sich nicht zurückziehen.");
  expect(w.count("hosts.ids.copied", 1)).toBe("1 ID kopiert");
  expect(w.count("hosts.ids.copied", 2)).toBe("2 IDs kopiert");
});

it("German window: a remote restart and the agent's results leave no English behind", async () => {
  const w = await load("#/session/x?lang=de");
  expect(w.failureText("Connection in progress. Please wait.")).toBe("Die Verbindung wird aufgebaut. Bitte warten Sie.");
  expect(w.fromCore("Restarting remote device")).toBe("Der entfernte Computer startet neu");
  const view = (state: string, detail: string, did: "install" | "remove") => w.agentView({ state, version: "0.2.0", installed_by: "session", detail, at: 0 }, did);
  // The host's line says the same as the window's own sentence: once is enough.
  expect(view("installed", "Installed 0.2.0, linked to 731204986; first report within five minutes.", "install").detail).toBe("");
  expect(view("installed", "Installed 0.2.0, linked to 731204986. The agent: x", "install").detail).toBe("Version 0.2.0 ist installiert und mit 731204986 verknüpft. Das Programm meldet: x");
  expect(view("removed-by-tether", "Removed: the agent's service, folders and enrolment are gone.", "remove")).toMatchObject({ text: "Entfernt: Dienst, Ordner und Registrierung des Programms sind gelöscht.", detail: "" });
  expect(view("busy", "Tether is installing the agent; ask for the status later", "install").detail).toBe("Tether ist gerade dabei, das Programm zu installieren; fragen Sie später nach dem Stand");
  expect(view("busy", "Tether is removing the agent (asking the person at this computer, or Windows' prompt is open); ask for the status later", "install").detail).toBe("Tether ist gerade dabei, das Programm zu entfernen (die Person am Computer wird gefragt, oder die Windows-Abfrage ist offen); fragen Sie später nach dem Stand");
});

it("German window: who asks for what, in one sentence", async () => {
  const w = await load("#/cm?lang=de");
  const c = { id: 1, peer_id: "1", name: "Eva" } as Parameters<typeof w.requestText>[0];
  expect(w.requestText(c, "123")).toBe("Eva (ID 123) möchte diesen Bildschirm sehen und steuern. Den Namen hat die andere Seite selbst gewählt, er ist nicht geprüft.");
  expect(w.requestText({ ...c, name: "", is_file_transfer: true }, "123")).toBe("Das Gerät mit der ID 123 möchte Dateien mit diesem Computer austauschen.");
});

// Names, what is compared and not shown, and what is the same in both languages.
const NOT_TEXTS = ["· TetherQS", "Tether", "ID", "ms", "REC", "id:m:", "Signed out.", "Block user input", "Unblock user input"];

it("no English text is written outside the table", () => {
  const files = import.meta.glob<string>(["../**/*.{ts,tsx}", "!../**/*.test.ts*", "!../**/*test-util.ts", "!./mock*.ts", "!./lang.ts"], { query: "?raw", import: "default", eager: true });
  const left: string[] = [];
  for (const [file, text] of Object.entries(files)) {
    const src = ts.createSourceFile(file, text, ts.ScriptTarget.Latest, true);
    const visit = (n: ts.Node) => {
      if (ts.isImportDeclaration(n) || ts.isTypeNode(n) || (ts.isJsxElement(n) && n.openingElement.tagName.getText() === "Kbd")) return; // Kbd translates
      const attr = ts.isJsxAttribute(n.parent) ? n.parent.name.getText() : "";
      const s = ts.isJsxText(n) || ts.isStringLiteralLike(n) || ts.isTemplateHead(n) || ts.isTemplateMiddleOrTemplateTail(n) ? n.text.trim() : "";
      // Shown for certain, or it reads like a sentence.
      if (ts.isJsxText(n) || ["title", "label", "aria-label", "placeholder", "desc"].includes(attr) ? /\p{L}{2}/u.test(s) : attr !== "className" && /^[A-Z][a-z']+,? [a-z]/.test(s)) left.push(`${file}: ${s}`);
      ts.forEachChild(n, visit);
    };
    ts.forEachChild(src, visit);
  }
  expect(Object.keys(files).length).toBeGreaterThan(40);
  expect(left.filter((l) => !NOT_TEXTS.includes(l.replace(/^\S+: /, "")))).toEqual([]);
});
