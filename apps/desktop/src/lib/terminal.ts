// What the terminal window (pages/Terminal.tsx) does with text. The computer on the other side is not trusted, nor
// is what a web page put into the clipboard.

/** Clipboard text as a shell may get it: without the invisible control characters a web page can hide in it (one of
 *  them would end the shell's paste mode early, and what follows would run at once). */
export function cleanPaste(text: string): string {
  // eslint-disable-next-line no-control-regex
  return text.replace(/\r\n?/g, "\n").replace(/[\x00-\x08\x0b-\x1f\x7f-\x9f]/g, "");
}

/** Lines of a paste; a line end after the last one runs it, so it counts as one more. */
export const pasteLines = (text: string) => text.split("\n").length;

export function bytes(base64: string): Uint8Array {
  return Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
}
