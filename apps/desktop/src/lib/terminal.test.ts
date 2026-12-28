import { expect, test } from "vitest";
import { bytes, cleanPaste, pasteLines } from "./terminal";

test("a paste cannot leave the shell's paste mode", () => {
  expect(cleanPaste("dir\x1b[201~\r\ndel *\r\n")).toBe("dir[201~\ndel *\n");
  expect(cleanPaste("a\tb\u0007\u009b1m\u007f \u00e4\u20ac")).toBe("a\tb1m \u00e4\u20ac");
});

test("a line end at the end already runs the line", () => {
  expect([pasteLines("dir"), pasteLines("dir\n"), pasteLines("a\nb")]).toEqual([1, 2, 2]);
});

test("output arrives byte for byte: a character can be cut in two", () => {
  expect([...bytes("w6Q="), ...bytes("4g==")]).toEqual([0xc3, 0xa4, 0xe2]);
});
