// node --test scripts/third-party.test.mjs
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { html, npm, render, shipped, texts, vcpkg } from "./third-party.mjs";

const folder = (t, files) => {
  const root = mkdtempSync(join(tmpdir(), "third-party-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const [name, text] of Object.entries(files)) {
    mkdirSync(join(root, name, ".."), { recursive: true });
    writeFileSync(join(root, name), text);
  }
  return root;
};

test("only the licence files of a package count, not sources with such a name", (t) => {
  const dir = folder(t, { "LICENSE-MIT": "MIT\r\ntext\n", COPYING: "GPL", "license.rs": "fn main() {}", "README.md": "no", "LICENSES/x": "no" });
  assert.deepEqual(texts(dir), ["GPL", "MIT\ntext"]);
});

test("code bundled inside a crate brings its own licence, its tests and documents do not", (t) => {
  const dir = folder(t, { "LICENSE-MIT": "wrapper", "libsodium/LICENSE": "ISC", "third_party/a/COPYING": "BSD", "copy/LICENSE": "wrapper", "tests/LICENSE": "no", ".github/license.yml": "no" });
  assert.deepEqual(texts(dir, true), ["wrapper", "ISC", "BSD"]);
  assert.deepEqual(texts(dir), ["wrapper"]);
});

test("crates of the program: through its dependencies, without build and test tools", () => {
  const dep = (pkg, ...kinds) => ({ pkg, dep_kinds: kinds.map((kind) => ({ kind })) });
  const meta = {
    packages: ["app", "a", "b", "tool", "tested"].map((id) => ({ id })),
    resolve: {
      root: "app",
      nodes: [
        { id: "app", deps: [dep("a", null, "build"), dep("tool", "build"), dep("tested", "dev")] },
        { id: "a", deps: [dep("b", null)] },
        ...["b", "tool", "tested"].map((id) => ({ id, deps: [] })),
      ],
    },
  };
  assert.deepEqual(shipped(meta).map((p) => p.id), ["a", "b"]);
});

test("npm packages without the development ones, native libraries by their copyright file", (t) => {
  const dir = folder(t, {
    "package-lock.json": JSON.stringify({ packages: { "": {}, "node_modules/react": { version: "19.0.0", license: "MIT" }, "node_modules/vite": { version: "7.0.0", dev: true } } }),
    "node_modules/react/LICENSE": "react text",
    "installed/x64/share/libvpx/copyright": "vpx text",
    "installed/x64/share/vcpkg-cmake/copyright": "tool",
    "installed/vcpkg/info/x": "",
  });
  assert.deepEqual(npm(dir).map((p) => [p.name, p.texts]), [["react 19.0.0", ["react text"]]]);
  assert.deepEqual(vcpkg(join(dir, "installed")).map((p) => [p.name, p.texts]), [["libvpx", ["vpx text"]]]);
});

test("the notices on top of a package's program are kept: its licence file can lack them", (t) => {
  const top = "/* Copyright (c) A */\n// Copyright (c) B";
  const dir = folder(t, {
    "package-lock.json": JSON.stringify({ packages: { "node_modules/x": { version: "1.0.0" }, "node_modules/y": { version: "1.0.0" } } }),
    "node_modules/x/LICENSE": "A's text",
    "node_modules/x/package.json": JSON.stringify({ main: "cjs", module: "x.mjs" }),
    "node_modules/x/x.mjs": `${top}\nvar a; /* Copyright inside */`,
    "node_modules/y/package.json": JSON.stringify({ main: "y.js" }),
    "node_modules/y/y.js": "/* nothing */ var b;",
  });
  assert.deepEqual(npm(dir).map((p) => p.texts), [["A's text", top], []]);
});

test("the same text is printed once, a package without one keeps its author, HTML is escaped", () => {
  const p = (name, texts) => ({ name, license: "MIT", by: "A. Author", url: "https://example.com", texts });
  const text = render([p("b 1", ["same <text>"]), p("a 1", ["same <text>"]), p("c 1", [])]);
  assert.equal(text.split("same <text>").length, 2);
  assert.match(text, /a 1, b 1/);
  assert.match(text, /c 1: MIT · A\. Author · https:\/\/example\.com/);
  assert.match(html(text), /same &lt;text>/);
});
