import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ArrowDownToLine, ArrowLeft, ArrowUpFromLine, CheckCircle2, File, Folder, FolderPlus, FolderSymlink, HardDrive, RefreshCw, Trash2, XCircle } from "lucide-react";
import { formatId, invoke, subscribe, videoChannel } from "../lib/ipc";
import { Button, IconButton, Logo, Modal, TextField, TitleBar } from "../components/ui";
import { decimal, fromCore, t, TEXTS } from "../lib/lang";
import { CodeForm } from "../components/CodeForm";
import { KeyForm } from "../components/KeyForm";
import { WindowsSessions } from "../components/WindowsSessions";
import { errorText } from "../lib/policy";
import { classify, failureText, onFailure, reconnectMinutes, type Series } from "../lib/reconnect";
import { SWITCH_LIMIT_MIN, windowGate, type WinQuestion, type WinSession } from "../lib/winsession";
import { clickSelect, emptySelection, moveSelect, selectAll } from "../lib/selection";
import { passwordWhy, RESUME_GRACE_MS } from "../lib/login";
import { DRIVES, join, parent } from "../lib/paths";
import { CANCELLED, CANCELLED_PART, cancelled, Deletes, ended, fail, finish, lose, Overwrites, requeue, SKIPPED, some, type Existing, type Job } from "../lib/transfers";

interface Entry {
  name: string;
  type: number;
  size: number;
  modified: number;
  is_hidden?: boolean;
}

// FileType of the core: Dir 0, DirLink 2, DirDrive 3 (a drive in the drive list), File 4, FileLink 5.
const isDir = (e: Entry) => e.type < 4;
const isLink = (e: Entry) => e.type === 2 || e.type === 5;

function fmtSize(n: number) {
  if (!n) return "—";
  const u = ["B", "KB", "MB", "GB", "TB"];
  let i = 0;
  while (n >= 1024 && i < u.length - 1) {
    n /= 1024;
    i++;
  }
  return `${decimal(n.toFixed(i ? 1 : 0))} ${u[i]}`;
}

let nextJob = 1;
// Jobs run side by side in the core (it interleaves them); a few at a time keeps each one moving.
const MAX_RUNNING = 2;
/** Folders are read again this long after the last change, so many small ones cost one reading. */
const RELOAD_MS = 300;
/** How often a lost file transfer looks whether the session it was opened from is back. */
const PARENT_MS = 1000;

const LOST = t("ft.lost");

/** `lost`: reconnecting; `down`: given up, `failed`: never started (policy, update required). */
type Link = "connecting" | "up" | "lost" | "down" | "failed";

export function FileTransfer({ sessionKey: key, peer }: { sessionKey: string; peer: string }) {
  const [link, setLink] = useState<Link>("connecting");
  const connected = link === "up";
  /** Why the connection is not up any more. */
  const [linkText, setLinkText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [password, setPassword] = useState<null | { wrong: boolean; why: string | null }>(null);
  const [code, setCode] = useState<null | { wrong: boolean }>(null);
  const [keyChanged, setKeyChanged] = useState(false);
  // A password typed in this window (only then is a rejection "wrong"), and the delayed screen.
  const typed = useRef(false);
  const pwTimer = useRef(0);
  const [pw, setPw] = useState("");
  const [remember, setRemember] = useState(false);
  const [existing, setExisting] = useState<Existing[]>([]);
  const [overwrites] = useState(() => new Overwrites());
  const [newFolder, setNewFolder] = useState<{ remote: boolean; name: string } | null>(null);
  // Folder creations under way (job id -> on the remote side): a refusal (no permission, name taken) has no job row to show it.
  const creates = useRef(new Map<number, boolean>());
  const [waiting, setWaiting] = useState(false);
  const [remoteSep, setRemoteSep] = useState("/");
  const localSep = navigator.userAgent.includes("Windows") ? "\\" : "/";
  const [local, setLocal] = useState<{ path: string; entries: Entry[] }>({ path: "", entries: [] });
  const [remote, setRemote] = useState<{ path: string; entries: Entry[] }>({ path: "", entries: [] });
  const [toDelete, setToDelete] = useState<{ path: string; entries: Entry[] } | null>(null);
  const [jobs, setJobs] = useState<Job[]>([]);
  const jobsRef = useRef(jobs);
  jobsRef.current = jobs;
  const [hostname, setHostname] = useState("");
  const [winQuestion, setWinQuestion] = useState<WinQuestion | null>(null);
  const [gate] = useState(() => windowGate(key));
  const series = useRef<Series | null>(null);
  const retryTimer = useRef(0);
  const everConnected = useRef(false);
  const limitMin = useRef(10);
  // This series let the host be asked once more, because the session it joins was itself just lost.
  const joinTried = useRef(false);
  /** Somebody has to act: the technician at the password screen, or the person at the remote computer. */
  const asking = useRef<boolean | { wrong: boolean }>(false);
  const enter = ({ ask, select }: { ask?: WinQuestion; select?: number }) => {
    if (select !== undefined) invoke("session_select_windows_session", { key, sid: select }).catch((e) => setError(errorText(e)));
    setWinQuestion(ask ?? null);
    setLink(gate.held ? "connecting" : "up");
    if (gate.held) {
      back.current = null;
      setRemote({ path: "", entries: [] });
    } else setJobs(requeue);
  };
  const chooseWindows = (s: WinSession, q: WinQuestion) => {
    enter(gate.pick(s, Date.now()));
    if (q.shown) loadRemote(""); // the listing that came while the dialog was open was not shown
  };
  // The folder each side shows or is about to show; `remoteShown` the one it shows.
  const localPathRef = useRef("");
  const remotePathRef = useRef("");
  const remoteShown = useRef("");
  /** The remote folder to go back to after a reconnect: the host lists its home folder first. */
  const back = useRef<string | null>(null);
  const [deletes] = useState(() => new Deletes());

  const loadLocal = useCallback(async (path: string) => {
    const before = localPathRef.current;
    localPathRef.current = path;
    try {
      const r = await invoke<{ path: string; entries: Entry[] }>("fs_local_dir", { path, hidden: false });
      if (localPathRef.current !== path) return;
      localPathRef.current = r.path || path;
      setLocal({ path: localPathRef.current, entries: sortEntries(r.entries) });
    } catch (e) {
      // A share that is gone fails many seconds later: of no interest once another folder is shown.
      if (localPathRef.current !== path) return;
      localPathRef.current = before;
      setError(errorText(e));
    }
  }, []);
  const loadRemote = useCallback(
    (path: string) => {
      remotePathRef.current = path;
      invoke("fs_remote_dir", { key, path, hidden: false }).catch((e) => setError(errorText(e)));
    },
    [key],
  );
  const reloads = useRef({ remote: 0, local: 0 });
  const reload = useCallback(
    (side: "remote" | "local") => {
      clearTimeout(reloads.current[side]);
      reloads.current[side] = window.setTimeout(() => (side === "remote" ? loadRemote(remotePathRef.current) : loadLocal(localPathRef.current)), RELOAD_MS);
    },
    [loadLocal, loadRemote],
  );

  /** One reconnect attempt. The host lets this window back in by itself only through the session it
   *  was opened from: wait for that one first, for as long as the series may last. */
  const attempt = async (forceRelay: boolean) => {
    const s = series.current;
    const parent = await invoke<string>("session_parent", { key }).catch(() => "none");
    if (!s || series.current !== s) return;
    if (parent === "waiting" && Date.now() - s.startedAt < limitMin.current * 60_000) retryTimer.current = window.setTimeout(() => attempt(forceRelay), PARENT_MS);
    else invoke("session_reconnect", { key, forceRelay }).catch((e) => down(errorText(e)));
  };
  const down = (text: string) => {
    series.current = null;
    clearTimeout(retryTimer.current);
    clearTimeout(pwTimer.current);
    setPassword(null);
    setCode(null);
    setLinkText(text);
    setLink("down");
  };
  const onLost = (p: { type: string; title: string; text: string; retry?: boolean }) => {
    clearTimeout(pwTimer.current);
    setWinQuestion(null);
    setWaiting(false);
    // The core reports nothing for what the connection took with it.
    setJobs(lose);
    setExisting([]);
    // What is asked for now would be lost without a word.
    setToDelete(null);
    setNewFolder(null);
    creates.current.clear();
    clearTimeout(reloads.current.remote);
    if (deletes.lose()) setError(t("ft.deleting.lost"));
    // The host also ends the connection to start again in the chosen Windows session.
    const limit = (everConnected.current && limitMin.current) || (gate.held === "switching" ? SWITCH_LIMIT_MIN : 0);
    // Nobody answered: no reconnecting only to ask again.
    const step = onFailure(series.current, asking.current ? "fatal" : classify(p), Date.now(), limit);
    asking.current = false;
    if (step.kind === "give-up") {
      down(everConnected.current ? `${LOST} ${failureText(p.text)}` : failureText(p.text));
      // Refused by the access list: with what the administrator needs to list this app (as in Session.tsx).
      if (p.text === TEXTS["core.access.refused"].en)
        invoke<{ fingerprint: string }>("team_identity").then(({ fingerprint: v }) => setLinkText((x) => (x.endsWith(fromCore(p.text)) ? `${x} ${t("team.fingerprint")}: ${v}` : x)), () => {});
      return;
    }
    if (!series.current) {
      joinTried.current = false;
      if (!gate.held) back.current = remoteShown.current;
    }
    series.current = step.series;
    setLink("lost");
    clearTimeout(retryTimer.current);
    retryTimer.current = window.setTimeout(() => attempt(step.forceRelay), step.delayMs);
  };
  const reconnect = () => {
    series.current = { attempt: 1, startedAt: Date.now() };
    joinTried.current = false;
    setLink(everConnected.current ? "lost" : "connecting");
    attempt(false);
  };
  /** The host wants a password or a click. While reconnecting that can mean that it did not see the
   *  other session's new connection yet: try once more before asking the technician. */
  const askLogin = async (show: () => void) => {
    const s = series.current;
    if (s && !joinTried.current) {
      joinTried.current = true;
      const parent = await invoke<string>("session_parent", { key }).catch(() => "none");
      if (series.current !== s) return;
      if (parent === "ready" || parent === "waiting") return attempt(false);
    }
    series.current = null;
    show();
  };

  useEffect(() => {
    let alive = true;
    const sub = subscribe("session", (e) => {
      const p = e.payload;
      switch (e.name) {
        case "peer_info": {
          // The host lists its home folder by itself right after login (`folder_files`). A
          // password prompt the core showed while the customer could still click Accept is over.
          clearTimeout(pwTimer.current);
          asking.current = false;
          setPassword(null);
          setCode(null);
          setWaiting(false);
          everConnected.current = true;
          series.current = null;
          enter(gate.login(p, Date.now()));
          setHostname(p.hostname);
          const win = (p.platform ?? "").toLowerCase().includes("win");
          setRemoteSep(win ? "\\" : "/");
          break;
        }
        case "folder_files": {
          // A job's own file list (id = job id) gives its total size; listings come with id 0.
          const del = deletes.listing(p.id, (p.entries ?? []).map((f: Entry) => f.name));
          if (del) {
            // The folder's files (names relative to it): remove each, then the emptied folders.
            Promise.all(del.paths.map((path, i) => invoke("fs_remove", { key, id: p.id, path, fileNum: i + 1, isRemote: true, isDir: false })))
              .then(() => invoke("fs_remove_empty_dirs", { key, id: p.id, path: del.dir, isRemote: true }))
              .catch((e) => setError(errorText(e)));
          } else if (p.id) setJobs((js) => js.map((j) => (j.id === p.id && p.total_size ? { ...j, total: p.total_size } : j)));
          else if (!p.is_local && !p.only_count) {
            const ask = gate.data();
            if (ask) enter({ ask });
            if (gate.held) break;
            const to = back.current;
            back.current = null;
            if (to && to !== p.path) {
              loadRemote(to);
              break;
            }
            remotePathRef.current = remoteShown.current = p.path;
            setRemote({ path: p.path, entries: sortEntries(p.entries ?? []) });
          }
          break;
        }
        case "job_progress":
          setJobs((js) => js.map((j) => (j.id === p.id ? { ...j, done: p.finished_size, speed: p.speed } : j)));
          break;
        case "job_done":
        case "job_error": {
          const err: string | undefined = e.name === "job_error" ? errorText(p.err) : undefined;
          if (deletes.answer(p.id, p.file_num, err)) {
            const left = deletes.result();
            if (left !== null) reload("remote");
            if (left) setError(left);
          } else if (!p.id) {
            // No job: the remote refused to list a folder (e.g. Tether's own files there) or to create an empty one of a transfer.
            if (err) {
              remotePathRef.current = remoteShown.current;
              setError(err);
            }
          } else if (creates.current.has(p.id)) {
            if (err) setError(err);
            else reload(creates.current.get(p.id) ? "remote" : "local");
            creates.current.delete(p.id);
          } else {
            const skipped = overwrites.skipped(p.id);
            setJobs((js) => (err === undefined ? finish(js, p.id, skipped) : fail(js, p.id, err, skipped)));
            const j = jobsRef.current.find((x) => x.id === p.id);
            if (j) reload(j.upload ? "remote" : "local");
          }
          break;
        }
        case "override_file": {
          // Never overwritten without asking; the job waits for the answer.
          const yes = overwrites.known(p, !!jobsRef.current.find((j) => j.id === p.id)?.resume);
          if (yes === undefined) setExisting((q) => [...q, p]);
          else override(p, yes);
          break;
        }
        case "msgbox":
          if (p.type === "input-password" || p.type === "re-input-password") {
            const why = passwordWhy(p.text, everConnected.current) ?? (p.type === "re-input-password" && !typed.current ? t("login.why.session") : null);
            const show = () => {
              series.current = null;
              asking.current = true;
              setPassword({ wrong: p.type === "re-input-password" && typed.current, why });
            };
            clearTimeout(pwTimer.current);
            // Opened from a session: the core asks first, then the host lets it join without a password.
            if (p.type === "input-password" && !p.text) pwTimer.current = window.setTimeout(() => askLogin(show), RESUME_GRACE_MS);
            else show();
          }
          else if (p.type === "input-2fa") {
            clearTimeout(pwTimer.current);
            series.current = null;
            setCode((asking.current = { wrong: p.title === "Wrong 2FA Code" }));
          }
          else if (p.text === TEXTS["core.key.changed"].en) {
            series.current = null;
            clearTimeout(retryTimer.current);
            clearTimeout(pwTimer.current);
            setKeyChanged(true);
          }
          else if (p.type.startsWith("wait")) {
            clearTimeout(pwTimer.current);
            const show = () => {
              asking.current = true;
              setWaiting(true);
              setLink("connecting");
            };
            if (series.current) pwTimer.current = window.setTimeout(() => askLogin(show), RESUME_GRACE_MS);
            else show();
          }
          else if (p.type === "error" || p.type.startsWith("restarting")) onLost(p);
          break;
      }
    });
    (async () => {
      loadLocal(await invoke<string>("fs_home_dir"));
      limitMin.current = reconnectMinutes(await invoke<string>("session_policy_get", { id: "connect.reconnect-minutes" }).catch(() => ""));
      await sub.ready;
      // StrictMode's discarded first run must not start (and consume the pending login of) a session.
      if (!alive) return;
      await invoke("session_start", { key, peer, conn: "file-transfer", webcodecs: [], video: videoChannel(() => {}) });
    })().catch((e) => alive && (setLink("failed"), setError(errorText(e))));
    return () => {
      alive = false;
      sub.off();
      series.current = null;
      clearTimeout(pwTimer.current);
      clearTimeout(retryTimer.current);
      clearTimeout(reloads.current.remote);
      clearTimeout(reloads.current.local);
      invoke("session_close", { key });
    };
  }, [key, peer, loadLocal, loadRemote]);

  const transfer = (side: "local" | "remote", es: Entry[]) => {
    const upload = side === "local";
    const queued = es.map((e): Job => ({
      id: nextJob++,
      name: e.name,
      upload,
      from: join(upload ? local.path : remote.path, e.name, upload ? localSep : remoteSep),
      to: join(upload ? remote.path : local.path, e.name, upload ? remoteSep : localSep),
      total: isDir(e) ? 0 : e.size,
      done: 0,
      speed: 0,
      state: "queued",
    }));
    setJobs((js) => [...queued.reverse(), ...js]);
  };

  // Start queued jobs (oldest first) while fewer than MAX_RUNNING run.
  useEffect(() => {
    if (!connected) return;
    const free = MAX_RUNNING - jobs.filter((j) => j.state === "running").length;
    const start = jobs.filter((j) => j.state === "queued").reverse().slice(0, Math.max(0, free));
    if (!start.length) return;
    const ids = new Set(start.map((j) => j.id));
    setJobs((js) => js.map((j) => (ids.has(j.id) ? { ...j, state: "running" } : j)));
    for (const j of start) {
      invoke("fs_transfer", { key, id: j.id, path: j.from, to: j.to, hidden: true, isRemote: !j.upload, resume: !!j.resume }).catch((err) => setJobs((js) => fail(js, j.id, errorText(err))));
    }
  }, [jobs, key, connected]);

  const cancel = (j: Job) => {
    // The core reports nothing for a cancelled job: end it here so the queue moves on.
    if (j.state === "running") invoke("fs_cancel", { key, id: j.id }).catch((e) => setError(errorText(e)));
    setJobs((js) => js.map((x) => (x.id === j.id && !ended(x) ? cancelled(x) : x)));
    setExisting((q) => q.filter((x) => x.id !== j.id));
    if (j.state !== "queued") reload(j.upload ? "remote" : "local");
  };

  const override = (x: Existing, overwrite: boolean) => {
    invoke("fs_override", { key, id: x.id, fileNum: x.file_num, needOverride: overwrite, remember: false, isUpload: x.is_upload }).catch((e) => setError(errorText(e)));
  };
  const answerExisting = (x: Existing, overwrite: boolean, rest: boolean) => {
    overwrites.answer(x, overwrite, rest);
    setExisting((q) => q.filter((y) => y !== x));
    override(x, overwrite);
  };

  const removeRemote = (dir: string, es: Entry[]) => {
    setToDelete(null);
    Promise.all(
      es.map((e) => {
        const id = nextJob++;
        const path = join(dir, e.name, remoteSep);
        // A link is one entry: nothing behind it is listed or deleted.
        const folder = isDir(e) && !isLink(e);
        deletes.add(id, e.name, folder ? [path, remoteSep] : undefined);
        return invoke("fs_remove", { key, id, path, fileNum: 0, isRemote: true, isDir: folder });
      }),
    ).catch((e) => setError(errorText(e)));
  };

  if (code) {
    return (
      <Shell title={formatId(peer)}>
        <CodeForm sessionKey={key} wrong={code.wrong} onSent={() => asking.current === code /* else the answer is already here */ && ((asking.current = false), setCode(null))} className="m-auto w-[340px]" />
      </Shell>
    );
  }

  if (keyChanged) {
    const again = () => {
      setKeyChanged(false);
      setLink(everConnected.current ? "lost" : "connecting");
      invoke("session_reconnect", { key, forceRelay: false }).catch((e) => down(errorText(e)));
    };
    return (
      <Shell title={formatId(peer)}>
        <div className="flex min-h-0 flex-1 overflow-y-auto p-6">
          <KeyForm sessionKey={key} onTrusted={again} className="m-auto w-[380px] max-w-full" />
        </div>
      </Shell>
    );
  }

  if (password) {
    return (
      <Shell title={formatId(peer)}>
        <form
          className="m-auto w-[340px]"
          onSubmit={(e) => {
            e.preventDefault();
            typed.current = true;
            asking.current = false;
            invoke("session_login", { key, password: pw, remember }).catch((e) => setError(errorText(e)));
            setPassword(null);
            setPw("");
          }}
        >
          <div className="text-callout font-semibold">{t("login.required")}</div>
          <div className={`mt-1 text-caption ${password.wrong ? "text-danger" : "text-muted"}`}>{password.wrong ? t("login.wrong") : t("login.enter")}</div>
          {password.why && <div className="mt-1 text-footnote">{password.why}</div>}
          <div className="mt-1 text-footnote text-muted">{t("login.click.files")}</div>
          <input type="password" autoFocus aria-label={t("login.password")} value={pw} onChange={(e) => setPw(e.target.value)} className="mt-3 h-10 w-full rounded-xl border border-hairline bg-parchment px-3.5 text-caption outline-none focus-visible:border-focus" />
          <label className="mt-3 flex items-center gap-2 text-caption text-muted">
            <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} className="accent-[var(--accent)]" />
            {t("login.remember")}
          </label>
          <Button type="submit" variant="primary" className="mt-3 w-full" disabled={!pw}>
            {t("login.connect")}
          </Button>
        </form>
      </Shell>
    );
  }

  return (
    <Shell title={hostname ? `${hostname} · ${formatId(peer)}` : formatId(peer)}>
      {error && (
        <div className="mx-4 mb-2 flex items-center gap-2 rounded-xl bg-danger/10 px-3 py-2 text-caption text-danger">
          <XCircle size={15} /> {error}
          <button className="ml-auto text-footnote underline" onClick={() => setError(null)}>
            {t("dismiss")}
          </button>
        </div>
      )}
      {(link === "lost" || link === "down") && (
        <div role="status" className="mx-4 mb-2 flex items-center gap-2 rounded-xl bg-danger/10 px-3 py-2 text-caption text-danger">
          <XCircle size={15} className="shrink-0" /> {link === "lost" ? `${LOST} ${t("ft.reconnecting")}` : linkText}
          {link === "down" && (
            <Button size="sm" className="ml-auto shrink-0" onClick={reconnect}>
              {everConnected.current ? t("ft.reconnect") : t("again")}
            </Button>
          )}
        </div>
      )}
      <div className="grid min-h-0 flex-1 grid-cols-2 gap-3 px-4">
        <Pane
          title={t("ft.this")}
          icon={<HardDrive size={15} />}
          path={local.path}
          entries={local.entries}
          onOpen={(e) => loadLocal(join(local.path, e.name, localSep))}
          onUp={() => loadLocal(parent(local.path, localSep))}
          onRefresh={() => loadLocal(local.path)}
          onNewFolder={connected && local.path && local.path !== DRIVES ? () => setNewFolder({ remote: false, name: "" }) : undefined}
          onTransfer={(es) => transfer("local", es)}
          transferIcon={<ArrowUpFromLine size={15} />}
          transferLabel={t("ft.upload")}
          onDropFrom="remote"
          onDrop={(names) => transfer("remote", named(remote.entries, names))}
        />
        <Pane
          title={hostname || t("ft.remote")}
          icon={<HardDrive size={15} />}
          path={remote.path}
          entries={remote.entries}
          loading={!connected}
          loadingText={link === "failed" || link === "down" ? t("ft.notconnected") : link === "lost" ? t("ft.reconnecting") : waiting ? t("waiting") : t("connecting")}
          onOpen={(e) => loadRemote(join(remote.path, e.name, remoteSep))}
          onUp={() => loadRemote(parent(remote.path, remoteSep))}
          onRefresh={() => loadRemote(remote.path)}
          onTransfer={(es) => transfer("remote", es)}
          transferIcon={<ArrowDownToLine size={15} />}
          transferLabel={t("ft.download")}
          onNewFolder={connected && remote.path && remote.path !== DRIVES ? () => setNewFolder({ remote: true, name: "" }) : undefined}
          onDelete={connected ? (entries) => setToDelete({ path: remote.path, entries }) : undefined}
          onDropFrom="local"
          onDrop={(names) => transfer("local", named(local.entries, names))}
        />
      </div>
      <Jobs jobs={jobs} onCancel={cancel} onClear={() => setJobs((js) => js.filter((j) => !ended(j)))} />
      {connected && newFolder !== null && (
        <Modal width={360} onClose={() => setNewFolder(null)}>
          <form
            onSubmit={(e) => {
              e.preventDefault();
              const n = newFolder.name.trim();
              if (!n) return;
              setNewFolder(null);
              // One folder in this folder: the core would create a whole path, and reports an
              // existing folder as created.
              const here = newFolder.remote ? remote.entries : local.entries;
              if (/[\\/]/.test(n) || n === "." || n === "..") return setError(t("ft.newfolder.slash"));
              if (here.some((e) => e.name.toLowerCase() === n.toLowerCase())) return setError(t("ft.newfolder.exists", { name: n }));
              const id = nextJob++;
              creates.current.set(id, newFolder.remote);
              const path = newFolder.remote ? join(remote.path, n, remoteSep) : join(local.path, n, localSep);
              // The listing is read again when the job reports done (`job_done`).
              invoke("fs_create_dir", { key, id, path, isRemote: newFolder.remote }).catch((e) => setError(errorText(e)));
            }}
          >
            <h2 className="text-headline font-semibold">{t("ft.newfolder")}</h2>
            <p className="mt-2 text-callout text-muted">{t("ft.newfolder.where", { where: newFolder.remote ? t("remote") : t("local"), path: (newFolder.remote ? remote.path : local.path) || t("ft.newfolder.here") })}</p>
            <TextField className="mt-4" aria-label={t("ft.newfolder.name")} placeholder={t("ft.newfolder.name")} value={newFolder.name} onChange={(e) => setNewFolder({ ...newFolder, name: e.target.value.slice(0, 255) })} />
            <div className="mt-6 flex gap-2">
              <Button type="button" className="flex-1" onClick={() => setNewFolder(null)}>
                {t("cancel")}
              </Button>
              <Button type="submit" variant="primary" className="flex-1" disabled={!newFolder.name.trim()}>
                {t("ft.newfolder.create")}
              </Button>
            </div>
          </form>
        </Modal>
      )}
      {winQuestion && <WindowsSessions q={winQuestion} onChoose={(s) => chooseWindows(s, winQuestion)} />}
      {!winQuestion && existing[0] && <Overwrite key={`${existing[0].id}:${existing[0].file_num}`} x={existing[0]} onAnswer={(o, rest) => answerExisting(existing[0], o, rest)} />}
      {connected && toDelete && (
        <Modal width={360} onClose={() => setToDelete(null)}>
          <h2 className="text-headline font-semibold">{toDelete.entries.length === 1 ? t("ft.delete.ask", { name: toDelete.entries[0].name }) : t("ft.delete.ask.n", { n: toDelete.entries.length })}</h2>
          <p className="mt-2 break-all font-mono text-caption">{toDelete.entries.length === 1 ? join(toDelete.path, toDelete.entries[0].name, remoteSep) : toDelete.path}</p>
          <p className="mt-2 text-callout text-muted">{deleteText(toDelete.entries, hostname)}</p>
          <div className="mt-6 flex gap-2">
            {/* First button: it has the focus, so Enter does not delete. */}
            <Button className="flex-1" onClick={() => setToDelete(null)}>
              {t("cancel")}
            </Button>
            <Button variant="danger" className="flex-1" onClick={() => removeRemote(toDelete.path, toDelete.entries)}>
              {t("ft.delete")}
            </Button>
          </div>
        </Modal>
      )}
    </Shell>
  );
}

/** What a delete takes with it: a folder with its content, of a link only the link itself. */
function deleteText(es: Entry[], hostname: string): string {
  const host = hostname && ` ${hostname}`;
  const folders = es.some((e) => isDir(e) && !isLink(e)) ? t("ft.delete.folders") : "";
  if (es.length > 1) return t("ft.delete.many", { host, folders, links: es.some(isLink) ? t("ft.delete.links") : "" });
  return isLink(es[0]) ? t("ft.delete.link", { host }) : t("ft.delete.one", { host, folders });
}

/** A file with this name exists at the destination: overwrite or skip, for this file or the rest of the job. Escape skips. */
function Overwrite({ x, onAnswer }: { x: Existing; onAnswer: (overwrite: boolean, rest: boolean) => void }) {
  const [rest, setRest] = useState(false);
  return (
    <Modal width={400} onClose={() => onAnswer(false, false)}>
      <h2 className="text-headline font-semibold">{t("ft.exists")}</h2>
      <p className="mt-2 break-all font-mono text-caption">{x.to}</p>
      <p className="mt-2 text-callout text-muted">{t(x.is_identical ? "ft.exists.same" : "ft.exists.text", { where: x.is_upload ? t("remote") : t("local") })}</p>
      <label className="mt-4 flex items-center gap-2 text-caption">
        <input type="checkbox" checked={rest} onChange={(e) => setRest(e.target.checked)} className="accent-[var(--accent)]" />
        {t("ft.exists.rest")}
      </label>
      <div className="mt-6 flex gap-2">
        <Button className="flex-1" onClick={() => onAnswer(false, rest)}>
          {t("ft.skip")}
        </Button>
        <Button variant="danger" className="flex-1" onClick={() => onAnswer(true, rest)}>
          {t("ft.overwrite")}
        </Button>
      </div>
    </Modal>
  );
}

const byName = new Intl.Collator(undefined, { numeric: true });
function sortEntries(e: Entry[]) {
  return [...e].sort((a, b) => Number(isDir(b)) - Number(isDir(a)) || byName.compare(a.name, b.name));
}

function named(es: Entry[], names: string[]) {
  const s = new Set(names);
  return es.filter((e) => s.has(e.name));
}

function Shell({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="flex h-full flex-col">
      <TitleBar>
        <Logo size={20} />
        <span className="text-caption font-semibold">{t("ft.title")}</span>
        <span className="truncate text-caption text-muted">{title}</span>
      </TitleBar>
      {children}
    </div>
  );
}

interface PaneProps {
  title: string;
  icon: React.ReactNode;
  path: string;
  entries: Entry[];
  loading?: boolean;
  loadingText?: string;
  onOpen: (e: Entry) => void;
  onUp: () => void;
  onRefresh: () => void;
  onTransfer: (es: Entry[]) => void;
  transferIcon: React.ReactNode;
  transferLabel: string;
  onNewFolder?: () => void;
  onDelete?: (es: Entry[]) => void;
  onDropFrom: "local" | "remote";
  onDrop: (names: string[]) => void;
}

// Rows of one height, only those in view in the page (as in components/hosts/HostTable.tsx).
const ROW = 32;
const OVERSCAN = 8;

function Pane(p: PaneProps) {
  const [over, setOver] = useState(false);
  const [sel, setSel] = useState(emptySelection);
  const list = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(600);
  // Before the new folder is drawn: a key pressed at once must not act on the old selection.
  useLayoutEffect(() => {
    setSel(emptySelection);
    list.current!.scrollTop = 0;
  }, [p.path]);
  useLayoutEffect(() => {
    const el = list.current!;
    const ro = new ResizeObserver(() => setHeight(el.clientHeight));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  const names = useMemo(() => p.entries.map((e) => e.name), [p.entries]);
  const chosen = useMemo(() => new Set(sel.names), [sel]);
  const selected = useMemo(() => p.entries.filter((e) => chosen.has(e.name)), [p.entries, chosen]);
  const n = selected.length;
  // Keep the cursor's row in view when the keyboard moves it.
  useEffect(() => {
    const el = list.current!;
    const y = sel.cursor === null ? -1 : names.indexOf(sel.cursor) * ROW;
    if (y < 0) return;
    if (y < el.scrollTop) el.scrollTop = y;
    else if (y + ROW > el.scrollTop + el.clientHeight) el.scrollTop = y + ROW - el.clientHeight;
  }, [sel.cursor]); // eslint-disable-line react-hooks/exhaustive-deps
  const first = Math.max(0, Math.min(Math.floor(top / ROW), names.length) - OVERSCAN);
  const last = Math.ceil((top + height) / ROW) + OVERSCAN;
  const onKey = (ev: React.KeyboardEvent) => {
    if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "a") setSel(selectAll(names, sel));
    else if (ev.key === "ArrowDown" || ev.key === "ArrowUp") setSel(moveSelect(names, sel, ev.key === "ArrowDown" ? 1 : -1, ev.shiftKey));
    else if (ev.key === "Enter" && n) n === 1 && isDir(selected[0]) ? p.onOpen(selected[0]) : p.onTransfer(selected);
    else if (ev.key === "Delete" && n && p.onDelete) p.onDelete(selected);
    else if (ev.key === "Escape" && n) setSel(emptySelection);
    else return;
    ev.preventDefault();
    ev.stopPropagation();
  };
  return (
    <div
      className={`flex min-h-0 flex-col overflow-hidden rounded-2xl border bg-tile transition ${over ? "border-accent ring-2 ring-accent/30" : "border-hairline"}`}
      onDragOver={(e) => {
        if (e.dataTransfer.types.includes(`x-tether/${p.onDropFrom}`)) {
          e.preventDefault();
          setOver(true);
        }
      }}
      onDragLeave={() => setOver(false)}
      onDrop={(e) => {
        setOver(false);
        const d = e.dataTransfer.getData(`x-tether/${p.onDropFrom}`);
        if (d) p.onDrop(JSON.parse(d));
      }}
    >
      <div className="flex items-center gap-2 border-b border-hairline px-3 py-2 max-[800px]:gap-1">
        <span className="shrink-0 text-muted">{p.icon}</span>
        <span className="min-w-0 truncate text-caption font-semibold" title={p.title}>{p.title}</span>
        <div className="flex-1" />
        {p.onNewFolder && (
          <IconButton label={t("ft.newfolder")} onClick={p.onNewFolder}>
            <FolderPlus size={15} />
          </IconButton>
        )}
        {p.onDelete && n > 0 && (
          <IconButton label={n > 1 ? t("ft.delete.n", { n }) : t("ft.delete")} onClick={() => p.onDelete!(selected)}>
            <Trash2 size={15} />
          </IconButton>
        )}
        <IconButton label={t("ft.refresh")} onClick={p.onRefresh}>
          <RefreshCw size={15} />
        </IconButton>
        <Button size="sm" variant="primary" className="shrink-0 whitespace-nowrap" disabled={!n} onClick={() => p.onTransfer(selected)}>
          {p.transferIcon} {p.transferLabel}
          {n > 1 && <span className="max-[800px]:hidden">{t("ft.items", { n })}</span>}
        </Button>
      </div>
      <div className="flex items-center gap-1 border-b border-hairline px-2 py-1.5">
        <IconButton label={t("ft.up")} onClick={p.onUp}>
          <ArrowLeft size={15} />
        </IconButton>
        <div className="truncate font-mono text-footnote text-muted" title={p.path}>
          {p.path || t("ft.drives")}
        </div>
      </div>
      <div
        ref={list}
        role="listbox"
        aria-multiselectable
        aria-label={p.title}
        tabIndex={0}
        onKeyDown={onKey}
        onScroll={(e) => setTop(e.currentTarget.scrollTop)}
        className="min-h-0 flex-1 select-none overflow-y-auto outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-accent/30"
      >
        {p.loading ? (
          <div className="grid h-full place-items-center px-4 text-center text-caption text-muted">{p.loadingText ?? t("connecting")}</div>
        ) : p.entries.length === 0 ? (
          <div className="grid h-full place-items-center text-caption text-muted">{t("ft.empty")}</div>
        ) : (
          <div role="presentation" className="relative" style={{ height: names.length * ROW }}>
            {p.entries.slice(first, last).map((e, i) => (
              <div
                key={e.name}
                role="option"
                aria-selected={chosen.has(e.name)}
                aria-setsize={names.length}
                aria-posinset={first + i + 1}
                style={{ height: ROW, transform: `translateY(${(first + i) * ROW}px)` }}
                draggable
                onDragStart={(ev) => {
                  // Dragging a selected row takes the whole selection, any other row only itself.
                  const drag = chosen.has(e.name) ? sel.names : [e.name];
                  if (drag.length === 1) setSel(clickSelect(names, sel, e.name));
                  ev.dataTransfer.setData(`x-tether/${p.onDropFrom === "local" ? "remote" : "local"}`, JSON.stringify(drag));
                }}
                onClick={(ev) => setSel(clickSelect(names, sel, e.name, { toggle: ev.ctrlKey || ev.metaKey, range: ev.shiftKey }))}
                onDoubleClick={() => (isDir(e) ? p.onOpen(e) : p.onTransfer([e]))}
                className={`absolute inset-x-1 top-0 flex cursor-default items-center gap-2.5 rounded-lg px-2.5 text-caption ${chosen.has(e.name) ? "bg-accent/15" : "hover:bg-parchment"}`}
              >
                {isDir(e) && isLink(e) ? <FolderSymlink size={16} className="shrink-0 text-accent" /> : isDir(e) ? <Folder size={16} className="shrink-0 text-accent" /> : <File size={16} className="shrink-0 text-muted" />}
                <span className="min-w-0 flex-1 truncate" title={e.name}>
                  {e.name}
                </span>
                <span className="w-20 shrink-0 text-right font-mono text-footnote text-muted">{isDir(e) ? "" : fmtSize(e.size)}</span>
              </div>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function Jobs({ jobs, onCancel, onClear }: { jobs: Job[]; onCancel: (j: Job) => void; onClear: () => void }) {
  if (!jobs.length) return <div className="h-4" />;
  const finished = jobs.filter(ended).length;
  const total = jobs.reduce((a, j) => a + j.total, 0);
  const done = jobs.reduce((a, j) => a + (j.state === "done" ? j.total : Math.min(j.done, j.total)), 0);
  return (
    <div className="m-4 mt-3 max-h-40 overflow-y-auto rounded-2xl border border-hairline bg-tile">
      <div className="flex items-center justify-between px-3 py-2">
        <span className="text-caption">
          <span className="font-semibold">{t("ft.transfers")}</span>
          <span className="ml-2 text-muted" data-testid="ft-overall">
            {t("ft.finished", { n: finished, all: jobs.length })}{total && finished < jobs.length ? ` · ${Math.floor((done / total) * 100)}%` : ""}
          </span>
        </span>
        <button className="text-footnote text-muted hover:text-ink" onClick={onClear}>
          {t("ft.clear")}
        </button>
      </div>
      {jobs.map((j) => {
        const pct = j.total ? Math.min(100, (j.done / j.total) * 100) : j.state === "done" ? 100 : 0;
        const short = j.err === CANCELLED || j.err === SKIPPED;
        const kept = j.state === "done" ? (j.skipped ?? []) : [];
        return (
          <div key={j.id} data-testid="ft-job" className="flex flex-wrap items-center gap-x-3 border-t border-hairline px-3 py-2 text-caption">
            {j.upload ? <ArrowUpFromLine size={14} className="text-muted" /> : <ArrowDownToLine size={14} className="text-muted" />}
            <span className="w-48 truncate" title={j.name}>
              {j.name}
            </span>
            <div role="progressbar" aria-label={j.name} aria-valuemin={0} aria-valuemax={100} aria-valuenow={Math.round(pct)} className="h-1.5 flex-1 overflow-hidden rounded-full bg-parchment">
              <div className={`h-full origin-left transition-transform ${j.state === "error" ? "bg-danger" : "bg-accent"}`} style={{ transform: `scaleX(${pct / 100})` }} />
            </div>
            <span className="w-32 text-right font-mono text-footnote text-muted">
              {j.state === "queued" ? t("ft.queued") : j.state === "running" ? `${fmtSize(j.speed)}/s` : j.state === "lost" ? <span className="text-danger">{t("ft.joblost")}</span> : j.state === "error" ? <span className="text-danger">{short ? j.err : j.err === CANCELLED_PART ? CANCELLED : t("ft.failed")}</span> : kept.length ? t("ft.done.skipped", { n: kept.length }) : <CheckCircle2 size={15} aria-label={t("ft.done")} className="ml-auto text-ok" />}
            </span>
            {!ended(j) && (
              <button aria-label={t("ft.cancel", { name: j.name })} className="text-muted hover:text-danger" onClick={() => onCancel(j)}>
                <XCircle size={15} />
              </button>
            )}
            {j.state === "error" && !short && <p className="w-full select-text break-words text-footnote text-danger">{j.err}</p>}
            {kept.length > 0 && <p className="w-full select-text break-words text-footnote text-muted">{t("ft.skipped.list", { list: some(kept) })}</p>}
          </div>
        );
      })}
    </div>
  );
}
