// What the file transfer window knows about its jobs, its overwrite answers and its deletes
// (pages/FileTransfer.tsx). The core reports nothing for jobs that a lost connection cut off.
import { t } from "./lang";
import { join } from "./paths";

export interface Job {
  id: number;
  name: string;
  upload: boolean;
  from: string;
  to: string;
  total: number;
  done: number;
  speed: number;
  /** `lost`: cut off by the connection, queued again once it is back. */
  state: "queued" | "running" | "lost" | "done" | "error";
  err?: string;
  /** Files that were there already and that the user chose to keep. */
  skipped?: string[];
  /** Started before the connection was lost: files that arrived are not sent again. */
  resume?: boolean;
}

/** Ends that are no failure: shown as this one word. */
export const SKIPPED = t("ft.skipped");
export const CANCELLED = t("ft.cancelled");

export const ended = (j: Job) => j.state === "done" || j.state === "error";

/** Only a running job can end: a late report must not turn an error into "done", or the reverse. */
const end = (js: Job[], id: number, f: (j: Job) => Partial<Job>) => js.map((j) => (j.id === id && j.state === "running" ? { ...j, ...f(j) } : j));

export const finish = (js: Job[], id: number, skipped: string[]) => end(js, id, (j) => ({ state: "done", done: j.total || j.done, skipped }));

export const fail = (js: Job[], id: number, err: string, skipped: string[] = []) =>
  // The core's word for a single file that was not sent: kept by the user, or there since before the connection was lost.
  err === "skipped" && !skipped.length ? finish(js, id, []) : end(js, id, () => ({ state: "error", err: err === "skipped" ? SKIPPED : err }));

export const lose = (js: Job[]) => js.map((j): Job => (j.state === "running" ? { ...j, state: "lost", speed: 0 } : j));

export const requeue = (js: Job[]) => js.map((j): Job => (j.state === "lost" ? { ...j, state: "queued", resume: true } : j));

export const CANCELLED_PART = t("ft.part");

/** Only a transfer that never lost its connection has its partial file removed by the core. */
export const cancelled = (j: Job): Job => ({ ...j, state: "error", err: j.state === "lost" || j.resume ? CANCELLED_PART : CANCELLED });

/** The core's question before it writes over a file that exists (`override_file`). */
export interface Existing {
  id: number;
  file_num: number;
  to: string;
  is_upload: boolean;
  is_identical: boolean;
}

interface Answers {
  /** For every file not answered by itself. */
  rest?: boolean;
  given: Map<string, boolean>;
  skipped: Set<string>;
}

/** The overwrite answers of each job. Kept here, not in the core, so they hold after a reconnect. */
export class Overwrites {
  private jobs = new Map<number, Answers>();

  /** The answer given before, for this file or for the rest of the job; undefined: ask. */
  known(x: Existing, resumed: boolean): boolean | undefined {
    if (resumed && x.is_identical) return false; // arrived before the connection was lost
    const j = this.jobs.get(x.id);
    const yes = j?.given.get(x.to) ?? j?.rest;
    if (yes !== undefined) this.answer(x, yes, false);
    return yes;
  }

  answer(x: Existing, overwrite: boolean, rest: boolean) {
    const j: Answers = this.jobs.get(x.id) ?? { given: new Map(), skipped: new Set() };
    this.jobs.set(x.id, j);
    if (rest) j.rest = overwrite;
    j.given.set(x.to, overwrite);
    if (!overwrite) j.skipped.add(x.to);
  }

  skipped(id: number): string[] {
    return [...(this.jobs.get(id)?.skipped ?? [])];
  }
}

const SHOWN = 5;
/** "a, b and 3 more" */
export const some = (all: string[], sep = ", ") => {
  const list = all.slice(0, SHOWN).join(sep);
  return all.length > SHOWN ? t("ft.more", { list, n: all.length - SHOWN }) : list;
};

/** Remote deletes under way. A folder is one entry: its files, then the emptied folders. */
export class Deletes {
  private all = new Map<number, { name: string; dir?: [string, string]; files: string[]; left: number }>();
  private errors: string[] = [];

  /** `dir`: a folder's path and separator; its file list comes first. */
  add(id: number, name: string, dir?: [string, string]) {
    this.all.set(id, { name, dir, files: [], left: 1 });
  }

  /** The file list of a folder being deleted: the folder and the paths to delete in it. */
  listing(id: number, files: string[]): { dir: string; paths: string[] } | undefined {
    const d = this.all.get(id);
    if (!d?.dir) return;
    const [dir, sep] = d.dir;
    Object.assign(d, { dir: undefined, files, left: files.length + 1 });
    return { dir, paths: files.map((f) => join(dir, f, sep)) };
  }

  /** The answer for one file (`num` from 1) or the entry itself (0). False: not a delete. */
  answer(id: number, num: number, err?: string): boolean {
    const d = this.all.get(id);
    if (!d) return false;
    const file = d.files[num - 1];
    // A folder that is not empty because of a file named already is not named too.
    if (err && (file || !this.errors.some((e) => e.startsWith(`${d.name}/`)))) this.errors.push(`${file ? `${d.name}/${file}` : d.name} (${err})`);
    if (!--d.left) this.all.delete(id);
    return true;
  }

  /** What to say once every delete was answered; null while some are not. */
  result(): string | null {
    if (this.all.size) return null;
    const e = this.errors;
    this.errors = [];
    return e.length ? t("ft.notdeleted", { list: some(e, "; ") }) : "";
  }

  /** The connection is gone, and the answers with it. True if a delete was under way. */
  lose(): boolean {
    const n = this.all.size;
    this.all.clear();
    this.errors = [];
    return n > 0;
  }
}
