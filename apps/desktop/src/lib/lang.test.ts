import { afterEach, expect, it, vi } from "vitest";
import { TEXTS } from "./lang";

const names = (s: string) => (s.match(/\{\w+\}/g) ?? []).sort();
// The same word in both languages.
const SAME = ["cm.tab.chat", "chat", "sharpen.auto", "stat.sharpen.auto", "health.ok", "software", "software.no", "software.name", "software.version"];

/** The modules as a window with this address loads them. */
async function load(hash: string) {
  vi.stubGlobal("location", { hash });
  vi.resetModules();
  return { ...(await import("./lang")), ...(await import("./policy")), ...(await import("./cm")), ...(await import("./agent")), ...(await import("./reconnect")) };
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
  for (const hash of ["#/cm?lang=de", "#/session/x?peer=1&conn=file-transfer&lang=de"]) expect((await load(hash)).lang, hash).toBe("de");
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
