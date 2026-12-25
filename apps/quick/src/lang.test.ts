// node --test src/lang.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import { setLang, t, TEXTS } from "./lang.ts";

const names = (s: string) => (s.match(/\{\w+\}/g) ?? []).sort();
// The same word in both languages.
const SAME = ["id", "invite.use", "tab.chat", "status.offline", "diag.version", "diag.updates", "diag.server", "diag.server.n", "diag.proxy"];

test("every text exists in both languages, with the same placeholders", () => {
  for (const [key, { en, de }] of Object.entries(TEXTS)) {
    assert.ok(en.trim() && de.trim(), key);
    assert.deepEqual(names(de), names(en), key);
    assert.equal((en as string) === de, SAME.includes(key), `${key}: ${de}`);
  }
});

test("texts are filled in, in the language that was set", () => {
  globalThis.document = { documentElement: {} } as Document;
  assert.equal(t("copy", { what: "ID" }), "Copy ID");
  setLang("de");
  assert.equal(document.documentElement.lang, "de");
  // A value that looks like a placeholder or a replacement pattern stays as it is.
  assert.equal(t("accepted", { name: "{name} $&" }), "Zugriff erlaubt: {name} $& ist jetzt verbunden");
});
