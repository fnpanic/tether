import { Fragment, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { Check, ChevronRight, RefreshCw, Trash2, X } from "lucide-react";
import { useApp, type Proposal } from "../App";
import { api, bytes, host, inTauri, invoke, SERVICE, target, visible, when, type Device, type RelayResult } from "../lib/ipc";
import { adoption } from "../lib/devices";
import { idle, percent, track, type Progress } from "../lib/progress";
import { mockListen } from "../lib/mock";
import { pageHtml } from "../lib/page-template";
import { isMe } from "../lib/roles";
import { PublishSheet, RelayResults } from "../components/publish";
import { CleanupSheet } from "../components/cleanup";
import { compareVersion, customFields, customRollout, defaultCustom, describeRamp, groupReleases, haltNote, minimumProblem, rampSteps, rolloutProblem, rolloutState, releaseToast, Tally, type CustomRamp, type IndexView, type ReleaseGroup } from "../lib/releases";
import { Badge, Button, Card, ErrorText, IconButton, Label, Modal, PageHeader, Segmented, Select, Sub, Table, TextArea, TextField, Toggle } from "../components/ui";
import { Proposals, ProposeSheet, removeProposal, useProposals } from "../components/proposals";

interface Release {
  channel: string;
  path: string;
  size: number;
  modified: number;
}
type Kind = "technician" | "customer";
type Platform = "windows-x86_64" | "darwin-universal";

interface OverviewRow {
  channel: string;
  kind: Kind;
  platform: Platform;
  /** Highest version uploaded to any relay. */
  latest: string;
  relays: { server: string; published: string | null; has_latest: boolean | null; error: string | null }[];
}

/** Remote file name; must match release::target in src-tauri/src/release.rs. */
const fileName = (kind: Kind, platform: Platform, v: string) =>
  platform === "windows-x86_64"
    ? kind === "technician"
      ? `Tether_${v}_x64-setup.exe`
      : `TetherQS-${v}.exe`
    : kind === "technician"
      ? `Tether_${v}_universal.app.tar.gz`
      : `TetherQS-${v}-universal.zip`;

const APP: Record<Kind, string> = { technician: "Technician app", customer: "Customer module" };
const OS: Record<Platform, string> = { "windows-x86_64": "Windows", "darwin-universal": "macOS" };
/** Table cell content: the app, with platform (and channel) below it. */
const ReleaseCell = ({ kind, platform, channel }: { kind: string; platform: string; channel?: string }) => (
  <>
    <p className="whitespace-nowrap">{APP[kind as Kind] ?? kind}</p>
    <Sub>{[OS[platform as Platform] ?? platform, channel].filter(Boolean).join(" · ")}</Sub>
  </>
);

const release = (p: Progress) => {
  const [kind, platform] = p.dir.split("/") as [Kind, Platform];
  return `${APP[kind] ?? kind} for ${OS[platform] ?? platform} ${p.version}`;
};

/** A ramp preset or a custom ramp; `value` as release_publish takes it (release::rollout). */
function RolloutPicker({ value, onChange }: { value: string; onChange: (v: string) => void }) {
  const custom = value.startsWith("custom:");
  const [fields, setFields] = useState<CustomRamp>(() => customFields(value) ?? defaultCustom);
  const set = (c: CustomRamp) => {
    setFields(c);
    onChange(customRollout(c));
  };
  const num = (k: keyof CustomRamp, label: string) => (
    <TextField
      type="number"
      className="w-[72px] shrink-0"
      min={k === "first" ? 1 : 0}
      max={k === "first" ? 100 : 720}
      step={k === "first" ? 1 : 0.5}
      value={Number.isNaN(fields[k]) ? "" : fields[k]}
      aria-label={label}
      onChange={(e) => set({ ...fields, [k]: e.target.value === "" ? NaN : Number(e.target.value) })}
    />
  );
  return (
    <div className="flex flex-col gap-2">
      <Segmented<string>
        label="Rollout"
        value={custom ? "custom" : value || "standard"}
        onChange={(v) => onChange(v === "custom" ? customRollout(fields) : v)}
        options={[
          { value: "standard", label: "Standard" },
          { value: "fast", label: "Fast" },
          { value: "now", label: "Immediately" },
          { value: "custom", label: "Custom" },
        ]}
      />
      {custom && (
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2 whitespace-nowrap text-caption">
          <span className="flex items-center gap-1.5">{num("first", "Percent of devices at once")} % at once</span>
          {fields.first < 10 && <span className="flex items-center gap-1.5">10 % after {num("h10", "Hours until 10 %")} h</span>}
          {fields.first < 50 && <span className="flex items-center gap-1.5">50 % after {num("h50", "Hours until 50 %")} h</span>}
          {fields.first < 100 && <span className="flex items-center gap-1.5">100 % after {num("h100", "Hours until 100 %")} h</span>}
        </div>
      )}
      {custom && <ErrorText error={rolloutProblem(value)} />}
    </div>
  );
}

function SecurityToggle({ checked, onChange }: { checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="flex items-center justify-between gap-4">
      <div>
        <p className="text-caption font-semibold">Security release</p>
        <p className="text-footnote text-muted">Skips the rollout: every device gets it at once.</p>
      </div>
      <Toggle label="Security release" checked={checked} onChange={onChange} />
    </div>
  );
}

/** Saves the rollout as the next publish's default (settings.rollout); never blocks the publish. */
function useRememberRollout() {
  const { state, reload } = useApp();
  return async (rollout: string) => {
    if (state.settings.rollout === rollout) return;
    await api.saveSettings({ ...state.settings, rollout }).then(reload, () => {});
  };
}

/** The ramp in words, for hints and review sheets. */
const rampText = (rollout: string, security: boolean) => (security ? "Security release: every device at once" : describeRamp(rampSteps(rollout)) || "—");

/** The publish run in progress: one press of Publish, whose builds all carry this id, so a Cancel
 *  pressed while the next build is starting still stops it (release_cancel). One sheet at a time. */
let run = 0;
const startRun = () => (run = Date.now() * 1000 + Math.floor(Math.random() * 1000));
const cancelRun = () => void invoke("release_cancel", { run });

/** Live view of a release upload (events from release_publish / release_sync). */
function UploadProgress() {
  const { state } = useApp();
  const [s, setS] = useState(idle);
  useEffect(() => {
    if (!inTauri) return mockListen("release-progress", (p: Progress) => setS((s) => track(s, p)));
    const un = listen<Progress>("release-progress", (e) => setS((s) => track(s, e.payload)));
    return () => void un.then((f) => f());
  }, []);
  const n = state.servers.length;
  return (
    <div className="rounded-xl border border-hairline p-3" aria-live="polite">
      {!s.current.length ? (
        <p className="text-caption text-muted">Working…</p>
      ) : (
        <>
          <p className="text-callout font-semibold">{release(s.current[0])}</p>
          {/* Every relay at once: one line and bar each. */}
          {s.current.map((c) => (
            <div key={c.server} className="mt-2">
              <p className="text-caption text-muted">
                {!c.server
                  ? `Signing ${c.file}…`
                  : c.server === "CDN"
                    ? `Cloudflare CDN · ${c.file || "working"}…`
                    : `Relay ${state.servers.indexOf(c.server) + 1} of ${n} · ${host(c.server)} · ${c.file === "latest.json" ? "writing latest.json" : c.file ? `uploading ${c.file}` : "files uploaded, waiting for the other relays"}`}
              </p>
              {c.server && c.total > 0 && (
                <>
                  <div className="mt-1 h-1.5 overflow-hidden rounded-full bg-tile-2" role="progressbar" aria-label={`Upload to ${target(c.server)}`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent(c)}>
                    <div className="h-full rounded-full bg-accent" style={{ width: `${percent(c)}%` }} />
                  </div>
                  <p className="mt-1 text-footnote text-muted">
                    {bytes(c.sent)} of {bytes(c.total)} · {percent(c)}%{c.sent === c.total ? " · waiting for the relay to confirm" : ""}
                  </p>
                </>
              )}
            </div>
          ))}
        </>
      )}
      {s.finished.length > 0 && (
        <ul className="mt-3 flex flex-col gap-1">
          {s.finished.map((f, i) => (
            <li key={i} className="flex items-start gap-2 text-caption">
              {f.error ? <X size={16} className="mt-0.5 shrink-0 text-danger" aria-label="Failed" /> : <Check size={16} className="mt-0.5 shrink-0 text-ok" aria-label="Done" />}
              <span>
                {release(f)} · <span className="font-semibold">{target(f.server)}</span>
              </span>
              {f.error && <span className="min-w-0 flex-1 select-text text-danger">{f.error}</span>}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** What a relay publishes for one release row, as a badge. */
function Published({ r, latest }: { r: OverviewRow["relays"][number]; latest: string }) {
  if (r.published === latest) return <Badge tone="ok">Published · latest</Badge>;
  if (r.published) return <Badge tone="warn" title={`Devices on this relay get ${r.published}; ${latest} is uploaded${r.has_latest ? " here" : " elsewhere"} but not published here.`}>Older · {r.published}</Badge>;
  return <Badge tone="danger" title={`${host(r.server)}: ${r.error ?? "no latest.json for this app and platform"}`}>Missing</Badge>;
}

function Overview() {
  const { toast } = useApp();
  const [data, setData] = useState<{ rows: OverviewRow[]; errors: string[] } | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [sync, setSync] = useState<OverviewRow | null>(null);
  const load = () => invoke<{ rows: OverviewRow[]; errors: string[] }>("releases_overview").then(setData, (e) => setError(e.message));
  useEffect(() => void load(), []);
  const servers = data?.rows[0]?.relays.map((r) => r.server) ?? [];

  return (
    <section className="mb-10">
      <div className="mb-3 flex items-end justify-between">
        <div>
          <h2 className="text-headline font-semibold">What devices get</h2>
          <p className="mt-1 text-caption text-muted">Published = the version in each relay's public latest.json. Latest = the highest version uploaded to any relay.</p>
        </div>
        <IconButton label="Refresh" onClick={load}>
          <RefreshCw size={16} />
        </IconButton>
      </div>
      <ErrorText error={error} />
      {data?.errors.map((e) => <ErrorText key={e} error={e} />)}
      <Table head={["Release", "Latest", ...servers.map(host), ...(SERVICE ? [] : [""])]} empty={data && !data.rows.length ? "No releases yet." : false}>
        {data?.rows.map((row) => {
          const missing = row.relays.filter((r) => r.published !== row.latest);
          const source = row.relays.some((r) => r.published === row.latest);
          return (
            <tr key={`${row.channel}/${row.kind}/${row.platform}`}>
              <td>
                <ReleaseCell kind={row.kind} platform={row.platform} channel={row.channel} />
              </td>
              <td className="font-semibold">{row.latest}</td>
              {row.relays.map((r) => (
                <td key={r.server}>
                  <Published r={r} latest={row.latest} />
                </td>
              ))}
              {!SERVICE && (
                <td className="text-right">
                  {missing.length > 0 &&
                    (source ? (
                      <Button size="sm" variant="secondary" title="Publish to missing relays" aria-label="Publish to missing relays" onClick={() => setSync(row)}>
                        Publish to missing
                      </Button>
                    ) : (
                      <span className="block min-w-28 text-footnote text-muted">Not published anywhere: use Sign and publish</span>
                    ))}
                </td>
              )}
            </tr>
          );
        })}
      </Table>
      {sync && (
        <PublishSheet
          title={`Publish ${sync.latest} to the missing relays`}
          action="Copy and publish"
          progress={<UploadProgress />}
          onClose={() => {
            setSync(null);
            load();
          }}
          cancel={cancelRun}
          run={async (skip) => {
            const r = await invoke<RelayResult[]>("release_sync", { channel: sync.channel, kind: sync.kind, platform: sync.platform, version: sync.latest, skip, run: startRun() });
            if (r.every((x) => x.ok)) toast(`${sync.latest} published on every relay`);
            return r;
          }}
        >
          <p className="text-callout">
            {APP[sync.kind]} for {OS[sync.platform]} {sync.latest}, channel {sync.channel}.
          </p>
          <p className="mt-2 text-caption text-muted">
            The files and their signatures are copied from a relay that publishes {sync.latest} (nothing is signed again). Each relay gets its own latest.json pointing at itself, files first, latest.json last. Relays that already publish it are left alone.
          </p>
        </PublishSheet>
      )}
    </section>
  );
}

interface Build {
  kind: Kind;
  platform: Platform;
  version: string;
  file: string;
  /** Highest version the relays publish on the channel; null = nothing yet. */
  published: string | null;
  newer: boolean;
  problem: string | null;
}

/**
 * One click for the usual release: the newest build of each app in the build folder (dist), signed
 * and published where it is newer than what the relays publish, then the download page rebuilt.
 */
function LatestBuilds({ onDone }: { onDone: () => void }) {
  const { state, reload, toast } = useApp();
  const remember = useRememberRollout();
  const s = state.settings;
  const [folder, setFolder] = useState<string>(s.release_folder ?? "");
  const [channel, setChannel] = useState("stable");
  const [builds, setBuilds] = useState<Build[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [notes, setNotes] = useState("");
  const [rollout, setRollout] = useState<string>(s.rollout ?? "standard");
  const [security, setSecurity] = useState(false);
  // A security release skips the ramp (every device at once): the Custom fields neither block nor travel.
  const ramp = security ? "now" : rollout;
  const [page, setPage] = useState(true);
  const [reviewing, setReviewing] = useState(false);
  const stable = channel.trim() === "stable";

  const scan = (f = folder) => {
    if (!f) return;
    setError(null);
    setBuilds(null);
    invoke<Build[]>("release_scan", { folder: f, channel: channel.trim() }).then(setBuilds, (e) => setError(e.message));
  };
  useEffect(() => scan(), [folder]);

  const choose = async () => {
    const f = await open({ directory: true, defaultPath: folder || undefined });
    if (typeof f !== "string") return;
    setFolder(f);
    await api.saveSettings({ ...s, release_folder: f });
    await reload();
  };

  const todo = (builds ?? []).filter((b) => b.newer && !b.problem);
  const stop = useRef(false);

  /** The result screen's summary, set by the last publishAll. */
  const summary = useRef("");

  /** Every release, then the page; one row per relay naming what went live there and what did not. */
  const publishAll = async (skip: string[]): Promise<RelayResult[]> => {
    stop.current = false;
    const id = startRun();
    // A relay that did not answer for one build is left out of the next ones (and the page) too.
    const t = new Tally(state.servers, [...skip]);
    if (!security) await remember(rollout);
    for (const b of todo) {
      const label = `${APP[b.kind]} ${OS[b.platform]} ${b.version}`;
      if (stop.current) {
        t.cancel(label);
        continue;
      }
      if (!t.targets().length) {
        t.none(label);
        continue;
      }
      try {
        const r = await invoke<RelayResult[]>("release_publish", {
          args: { file: b.file, kind: b.kind, platform: b.platform, channel: channel.trim(), version: b.version, notes, mandatory: false, minimum_version: "", forced: false, rollout: ramp, security },
          skip: t.skip,
          run: id,
        });
        t.results(label, r);
      } catch (e: any) {
        t.error(label, e.message);
      }
    }
    if (page && stable && !stop.current) {
      if (!t.targets().length) t.none("Download page");
      else {
        try {
          // The saved design: Standard (built-in) or the custom template (docs/download-page.md).
          const html = await pageHtml(s, state.servers, invoke, t.skip);
          t.results("Download page", await invoke<RelayResult[]>("page_publish", { html, skip: t.skip }));
        } catch (e: any) {
          t.error("Download page", e.message);
        }
      }
    }
    summary.current = t.summary();
    toast(t.toast([...new Set(todo.map((b) => b.version))].join(", ")));
    return t.rows();
  };

  return (
    <section className="mb-10">
      <h2 className="mb-3 text-headline font-semibold">Publish the latest builds</h2>
      <Card>
        <div className="grid grid-cols-[minmax(0,1fr)_160px] gap-x-6 gap-y-4">
          <Label text="Build folder" hint="Searched two levels deep, e.g. dist with windows, quick and macos inside. Remembered for next time.">
            <div className="flex gap-2">
              <TextField readOnly aria-label="Build folder" value={folder} placeholder="No folder chosen" />
              <Button onClick={choose}>Choose…</Button>
              <IconButton label="Scan again" onClick={() => scan()}>
                <RefreshCw size={16} />
              </IconButton>
            </div>
          </Label>
          <Label text="Channel">
            <TextField value={channel} onChange={(e) => setChannel(e.target.value)} onBlur={() => scan()} />
          </Label>
        </div>
        {folder && (
          <div className="mt-4">
            <ErrorText error={error} />
            {!error && (
              <Table head={["App", "Platform", "In the folder", "Relays publish", ""]} empty={!builds ? "Scanning…" : !builds.length ? "No Tether builds in this folder." : false}>
                {builds?.map((b) => (
                  <tr key={b.kind + b.platform}>
                    <td>{APP[b.kind]}</td>
                    <td>{OS[b.platform]}</td>
                    <td className="font-semibold" title={b.file}>
                      {b.version}
                    </td>
                    <td>{b.published ?? "—"}</td>
                    <td className="text-right">
                      {b.problem ? <Badge tone="danger">{b.problem}</Badge> : b.newer ? <Badge tone="warn">Will be published</Badge> : <Badge tone="ok">Up to date</Badge>}
                    </td>
                  </tr>
                ))}
              </Table>
            )}
          </div>
        )}
        <div className="mt-4 flex items-center justify-end gap-6">
          {stable && (
            <div className="flex items-center gap-3 text-caption">
              Then update the download page
              <Toggle label="Then update the download page" checked={page} onChange={setPage} />
            </div>
          )}
          <Button variant="primary" size="lg" disabled={!todo.length} onClick={() => setReviewing(true)}>
            {todo.length ? `Publish ${todo.length} new build${todo.length > 1 ? "s" : ""}…` : "Nothing new to publish"}
          </Button>
        </div>
      </Card>
      {reviewing && (
        <PublishSheet
          title="Publish the latest builds"
          action="Sign and publish"
          progress={<UploadProgress />}
          cdn
          blocked={!!rolloutProblem(ramp)}
          onClose={() => {
            setReviewing(false);
            scan();
            onDone();
          }}
          cancel={() => {
            stop.current = true;
            cancelRun();
          }}
          run={publishAll}
          summary={() => summary.current}
        >
          <ul className="flex flex-col gap-1 text-callout">
            {todo.map((b) => (
              <li key={b.kind + b.platform}>
                {APP[b.kind]} for {OS[b.platform]} <span className="font-semibold">{b.version}</span>
                <span className="text-muted"> (now {b.published ?? "none"})</span>
              </li>
            ))}
          </ul>
          <div className="mt-3 flex flex-col gap-3">
            <Label text="Release notes (optional)">
              <TextArea rows={2} value={notes} onChange={(e) => setNotes(e.target.value)} />
            </Label>
            <Label text="Rollout" hint={rampText(rollout, security)}>
              <RolloutPicker value={rollout} onChange={setRollout} />
            </Label>
            <SecurityToggle checked={security} onChange={setSecurity} />
          </div>
          <p className="mt-3 text-caption text-muted">
            Each build is signed with the update key and uploaded to every relay on channel {channel.trim()}: not mandatory, not forced, no minimum version (use Sign and publish below for those).
            {page && stable && " Then the download page is rebuilt with its saved title and text."}
          </p>
        </PublishSheet>
      )}
    </section>
  );
}

/** A DELETE the relay refused because the file is published (409, docs/release-cleanup.md §4.3). */
const published409 = (e: any) => /published release/.test(e?.message ?? "");

/** Clean-up settings (settings.prune): older versions kept, and the automatic run after each publish. */
function CleanupSettings({ onOpen }: { onOpen: () => void }) {
  const { state, reload, toast } = useApp();
  const s = state.settings;
  const [keep, setKeep] = useState<number>(s.prune?.keep ?? 2);
  const save = async (prune: { keep: number; auto: boolean }) => {
    await api.saveSettings({ ...s, prune });
    await reload();
    toast(prune.auto ? `Clean-up after each publish is on, keeping ${prune.keep} older version(s)` : "Clean-up settings saved");
  };
  const auto = !!s.prune?.auto;
  return (
    <Card className="mb-3">
      <div className="flex flex-wrap items-center justify-between gap-4">
        <div className="flex items-center gap-2 text-caption">
          Keep
          <TextField
            className="w-16"
            type="number"
            min={0}
            max={20}
            value={keep}
            aria-label="Older versions kept besides the published one"
            onChange={(e) => setKeep(Math.max(0, Math.min(20, Number(e.target.value) || 0)))}
            onBlur={() => keep !== (s.prune?.keep ?? 2) && save({ keep, auto })}
          />
          older version(s) besides the published one
        </div>
        <div className="flex items-center gap-3 text-caption">
          Clean up after each publish
          <Toggle label="Clean up after each publish" checked={auto} onChange={(v) => save({ keep, auto: v })} />
          <Button size="sm" variant="secondary" onClick={onOpen}>
            Clean up old releases…
          </Button>
        </div>
      </div>
      <p className="mt-2 text-footnote text-muted">
        Always kept: the version in the release index (also halted), the one in latest.json, newer ones, the older ones above, versions on the download page or the CDN, and files uploaded in the last 24 h.
      </p>
    </Card>
  );
}

/** A build file as a release proposal names it (backend file_hashes). */
export interface FileHash {
  name: string;
  sha256: string;
}
/** A release proposal's document. */
export interface ReleaseDoc {
  channel: string;
  app: string;
  platform: string;
  version: string;
  notes: string;
  /** Where the files are (a share, a build number). */
  where: string;
  files: FileHash[];
}

/** Release proposals (design 12.4): a publisher names the build, where its files are and each
 * file's SHA-256 (the proposal carries no files); a key holder reviews one (`review`), selects the
 * files, which are checked against those hashes before anything is signed, publishes, and the
 * proposal is removed. */
function ReleaseProposals({ review }: { review?: (p: Proposal) => void }) {
  const { can, toast } = useApp();
  const proposals = useProposals("release", can("read-proposals-release"));
  const [doc, setDoc] = useState<ReleaseDoc>({ channel: "stable", app: "technician", platform: "windows-x86_64", version: "", notes: "", where: "", files: [] });
  const [proposing, setProposing] = useState(false);
  const set = (k: keyof ReleaseDoc) => (e: { target: { value: string } }) => setDoc({ ...doc, [k]: e.target.value });
  const addFiles = async () => {
    const f = await open({ multiple: true });
    const paths = Array.isArray(f) ? f : typeof f === "string" ? [f] : [];
    if (paths.length) invoke<FileHash[]>("file_hashes", { paths }).then((h) => setDoc((d) => ({ ...d, files: [...d.files.filter((x) => !h.some((y) => y.name === x.name)), ...h] })), (e) => toast(e.message));
  };
  return (
    <>
      <Proposals kind="release" list={proposals.list} error={proposals.error} reload={proposals.load} review={review} />
      {can("propose-release") && (
        <>
          <h2 className="mb-3 text-headline font-semibold">Propose a release</h2>
          <Card>
            <p className="mb-3 text-caption text-muted">Stored on the relays for a key holder, unsigned: nothing is published until they sign the files and the release index with the update and admin keys.</p>
            <div className="grid grid-cols-2 gap-x-6 gap-y-4">
              <Label text="Channel">
                <TextField value={doc.channel} onChange={set("channel")} />
              </Label>
              <Label text="Version">
                <TextField value={doc.version} onChange={set("version")} placeholder="0.7.0" />
              </Label>
              <Label text="App">
                <Select value={doc.app} onChange={set("app")}>
                  <option value="technician">Technician app</option>
                  <option value="customer">Customer module</option>
                </Select>
              </Label>
              <Label text="Platform">
                <Select value={doc.platform} onChange={set("platform")}>
                  <option value="windows-x86_64">Windows</option>
                  <option value="darwin-universal">macOS</option>
                </Select>
              </Label>
              <Label text="Release notes">
                <TextArea rows={3} value={doc.notes} onChange={set("notes")} />
              </Label>
              <Label text="Where the build files are" hint="A share or a build number, for the key holder to fetch them">
                <TextArea rows={3} value={doc.where} onChange={set("where")} />
              </Label>
            </div>
            <div className="mt-4">
              <div className="flex items-center justify-between">
                <p className="text-caption font-semibold">Build files</p>
                <Button size="sm" onClick={addFiles}>
                  Add files…
                </Button>
              </div>
              <p className="text-footnote text-muted">Only their names and SHA-256 are stored: the key holder's Tether Manage signs only files with these hashes.</p>
              <ul className="mt-1 flex flex-col gap-0.5 text-footnote">
                {doc.files.map((f) => (
                  <li key={f.name}>
                    {f.name} <code className="select-text font-mono text-muted">{f.sha256}</code>
                  </li>
                ))}
              </ul>
            </div>
            <div className="mt-4 flex justify-end">
              <Button variant="primary" disabled={!doc.version.trim() || !doc.channel.trim() || !doc.files.length} onClick={() => setProposing(true)}>
                Propose…
              </Button>
            </div>
          </Card>
          {proposing && (
            <ProposeSheet
              kind="release"
              doc={doc}
              base=""
              changes={[`${doc.app === "customer" ? "Customer module" : "Technician app"} ${doc.version} for ${doc.platform} on ${doc.channel}`, ...(doc.where ? [`Files at: ${doc.where}`] : []), ...doc.files.map((f) => `${f.name} SHA-256 ${f.sha256}`)]}
              onClose={() => setProposing(false)}
              onDone={proposals.load}
            />
          )}
        </>
      )}
    </>
  );
}

export function Releases() {
  const { toast, state, can } = useApp();
  const remember = useRememberRollout();
  const [cleanup, setCleanup] = useState(false);
  const [file, setFile] = useState("");
  const [kind, setKind] = useState<Kind>("technician");
  const [platform, setPlatform] = useState<Platform>("windows-x86_64");
  const [channel, setChannel] = useState("stable");
  const [version, setVersion] = useState("");
  const [notes, setNotes] = useState("");
  const [mandatory, setMandatory] = useState(false);
  const [minimumVersion, setMinimumVersion] = useState("");
  const [forced, setForced] = useState(false);
  const [rollout, setRollout] = useState<string>(state.settings.rollout ?? "standard");
  const [security, setSecurity] = useState(false);
  // A security release skips the ramp (every device at once): the Custom fields neither block nor travel.
  const ramp = security ? "now" : rollout;
  const [reviewing, setReviewing] = useState(false);
  // The published version the one under review is lower than; publishing it then needs a tick.
  const [higher, setHigher] = useState<string | null>(null);
  const [allowLower, setAllowLower] = useState(false);
  const findHigher = () => {
    setHigher(null);
    setAllowLower(false);
    // Not readable: the publish itself checks again and refuses.
    return invoke<IndexView>("release_index", { channel: channel.trim() }).then((ix) => {
      const live = ix.entries.find((e) => e.key === `${kind}/${platform}`);
      if (live && !live.halted && compareVersion(version.trim(), live.version) < 0) setHigher(live.version);
    }, () => {});
  };
  const review = () => {
    setFromBuild(false);
    setReviewing(true);
    findHigher();
  };
  // A release proposal under review: its fields filled in, its files' SHA-256 checked before signing.
  const [fromProposal, setFromProposal] = useState<Proposal | null>(null);
  const [fromBuild, setFromBuild] = useState(false);
  // Null: no proposal. An empty list is one without files, which the backend refuses.
  const expect = fromProposal && ((fromProposal.doc as ReleaseDoc).files ?? []);
  const reviewProposal = (p: Proposal) => {
    const d = p.doc as ReleaseDoc;
    setFromProposal(p);
    setChannel(d.channel);
    setVersion(d.version);
    setKind(d.app as Kind);
    setPlatform(d.platform as Platform);
    setNotes(d.notes);
    toast(`Loaded the release proposal of ${p.author.name}: choose its file below.`);
  };
  const [list, setList] = useState<Release[] | null>(null);
  const [listError, setListError] = useState<string | null>(null);
  const [round, setRound] = useState(0);

  const load = () => api.admin<Release[]>("GET", "/api/admin/releases").then(setList, (e) => setListError(e.message));
  useEffect(() => void load(), []);

  const pick = async () => {
    const f = await open({ filters: [{ name: "Release file", extensions: ["exe", "gz", "zip"] }] });
    if (typeof f !== "string") return;
    setFile(f);
    const name = f.split(/[\\/]/).pop() ?? "";
    const known: [RegExp, Kind, Platform][] = [
      [/^Tether_(.+)_x64-setup\.exe$/i, "technician", "windows-x86_64"],
      [/^Tether_(.+)_universal\.app\.tar\.gz$/i, "technician", "darwin-universal"],
      [/^TetherQS-(.+)-universal\.zip$/i, "customer", "darwin-universal"],
      [/^TetherQS(?:-(.+))?\.exe$/i, "customer", "windows-x86_64"],
    ];
    for (const [re, k, p] of known) {
      const m = name.match(re);
      if (!m) continue;
      setKind(k);
      setPlatform(p);
      if (m[1]) setVersion(m[1]);
      break;
    }
  };

  const [openGroups, setOpenGroups] = useState<Set<string>>(new Set());
  const removeGroup = async (g: ReleaseGroup) => {
    const what = `${APP[g.dir.split("/")[0] as Kind] ?? g.dir} ${g.version} (${g.channel}, ${g.files.length} files)`;
    if (!(await ask(`Delete ${what} from every relay? Devices that still get this version from latest.json can no longer download it.`, { title: "Delete release", kind: "warning" }))) return;
    // Every file is tried; a failure does not leave the rest of the release behind.
    const failed: string[] = [];
    const guarded: string[] = [];
    const del = (path: string, force = false) => api.admin("DELETE", `/api/admin/release/${path}${force ? "?force=1" : ""}`);
    for (const f of g.files)
      await del(`${f.channel}/${f.path}`).catch((e: any) => {
        if (published409(e)) guarded.push(`${f.channel}/${f.path}`);
        else failed.push(`${f.path}: ${e.message}`);
      });
    if (guarded.length && (await ask(`${g.version} is the published release (in the release index or latest.json). Devices that update or reinstall now get a missing file until you publish again. Delete it anyway?`, { title: "Delete the published release", kind: "warning", okLabel: "Delete anyway" })))
      for (const p of guarded) await del(p, true).catch((e: any) => failed.push(`${p}: ${e.message}`));
    setListError(failed.length ? `Not deleted: ${failed.join("; ")}` : null);
    load();
  };

  const remove = async (r: Release) => {
    if (!(await ask(`Delete ${r.channel}/${r.path} from every relay?`, { title: "Delete file", kind: "warning" }))) return;
    const path = `/api/admin/release/${r.channel}/${r.path}`;
    try {
      await api.admin("DELETE", path).catch(async (e: any) => {
        if (!published409(e)) throw e;
        if (!(await ask(`${r.path.split("/").pop()} is what devices get now (the published release, latest.json or the release index). Deleting it breaks updates until you publish again. Delete it anyway?`, { title: "Delete a published file", kind: "warning", okLabel: "Delete anyway" }))) return;
        await api.admin("DELETE", `${path}?force=1`);
      });
      load();
    } catch (e: any) {
      setListError(e.message);
    }
  };

  const target = fileName(kind, platform, version || "<version>");

  if (SERVICE || !can("sign"))
    return (
      <>
        <PageHeader title="Releases" sub={`What each relay publishes. ${SERVICE ? "A key holder signs and publishes new installers, and stops a rollout, in Tether Manage on their PC." : "Signing and publishing new installers needs a key holder's keys."}`} />
        <ReleaseProposals />
        <Overview key={round} />
        <Rollouts key={`r${round}`} />
      </>
    );

  return (
    <>
      <PageHeader title="Releases" sub="What each relay publishes, and signing new installers with the update key." />
      <ReleaseProposals review={reviewProposal} />
      <LatestBuilds onDone={() => setRound((r) => r + 1)} />
      <Overview key={round} />
      <Rollouts key={`r${round}`} />

      <h2 className="mb-3 text-headline font-semibold">Sign and publish a new release</h2>
      {fromProposal && (
        <p className="mb-3 text-caption" role="status">
          <Badge tone="ink">Reviewing</Badge> the release proposal of {fromProposal.author.name}
          {isMe(state.signin, fromProposal.author) && <span className="text-warn"> (you proposed it yourself: no second person checks it)</span>}
. The proposal carries no files: choose them below. Tether Manage signs a file only if its SHA-256 is one the proposal names ({visible(expect?.map((f) => f.name).join(", ") || "none")}).{" "}
          <span className="text-warn">
            {(fromProposal.doc as ReleaseDoc).where ? `Not verified: the proposer says the files are at “${visible((fromProposal.doc as ReleaseDoc).where)}”, and the SHA-256 values are the proposer's too.` : "Not verified: the SHA-256 values are the proposer's."} Take the files from the build run itself and compare them with its SHA256SUMS.
          </span>{" "}
          <Button size="sm" variant="ghost" onClick={() => setFromProposal(null)}>
            Stop reviewing
          </Button>
        </p>
      )}
      <Card>
        <div className="grid grid-cols-2 gap-x-6 gap-y-4">
          <Label
            text="File"
            hint={
              file
                ? `Uploaded as ${channel}/${kind}/${platform}/${target}${kind === "technician" && platform === "darwin-universal" ? " with the .dmg next to it" : ""}`
                : "Windows: Tether_<version>_x64-setup.exe or TetherQS-<version>.exe. macOS: Tether_<version>_universal.app.tar.gz (its .dmg must be in the same folder) or TetherQS-<version>-universal.zip"
            }
          >
            <div className="flex gap-2">
              <TextField readOnly aria-label="File" value={file} placeholder="No file chosen" />
              <Button onClick={pick}>Choose…</Button>
            </div>
          </Label>
          <Label text="App">
            <Segmented<Kind> label="App" value={kind} onChange={setKind} options={[{ value: "technician", label: "Technician app" }, { value: "customer", label: "Customer module" }]} />
          </Label>
          <Label text="Platform">
            <Segmented<Platform> label="Platform" value={platform} onChange={setPlatform} options={[{ value: "windows-x86_64", label: "Windows" }, { value: "darwin-universal", label: "macOS" }]} />
          </Label>
          <Label text="Version">
            <TextField value={version} onChange={(e) => setVersion(e.target.value)} placeholder="0.3.1" />
          </Label>
          <Label text="Channel" hint="Devices follow the policy setting update.channel.">
            <TextField value={channel} onChange={(e) => setChannel(e.target.value)} />
          </Label>
          <div className="col-span-2">
            <Label text="Release notes">
              <TextArea rows={3} value={notes} onChange={(e) => setNotes(e.target.value)} />
            </Label>
          </div>
          <div className="flex items-center justify-between gap-4">
            <div>
              <p className="text-caption font-semibold">Mandatory</p>
              <p className="text-footnote text-muted">Must be installed before the app can be used for sessions.</p>
            </div>
            <Toggle label="Mandatory" checked={mandatory} onChange={setMandatory} />
          </div>
          <div className="flex items-center justify-between gap-4">
            <div>
              <p className="text-caption font-semibold">Forced</p>
              <p className="text-footnote text-muted">Install without asking after the policy countdown.</p>
            </div>
            <Toggle label="Forced" checked={forced} onChange={setForced} />
          </div>
          <div className="flex flex-col gap-1.5">
            <Label text="Minimum version" hint="Older versions are blocked. Leave empty for none.">
              <TextField value={minimumVersion} onChange={(e) => setMinimumVersion(e.target.value)} placeholder="0.3.0" />
            </Label>
            <ErrorText error={minimumProblem(version, minimumVersion)} />
          </div>
          <Label text="Rollout" hint={rampText(rollout, security)}>
            <RolloutPicker value={rollout} onChange={setRollout} />
          </Label>
          <SecurityToggle checked={security} onChange={setSecurity} />
        </div>
        <div className="mt-6 flex justify-end">
          <Button variant="primary" size="lg" disabled={!file || !version.trim() || !!rolloutProblem(ramp) || !!minimumProblem(version, minimumVersion)} onClick={review}>
            Review and publish…
          </Button>
        </div>
      </Card>
      {reviewing && (
        <PublishSheet
          title="Sign and publish release"
          action="Sign and publish"
          progress={<UploadProgress />}
          cdn
          blocked={(!!higher && !allowLower) || (!!fromProposal && !fromBuild)}
          onClose={() => {
            setReviewing(false);
            setRound((r) => r + 1);
            load();
          }}
          cancel={cancelRun}
          run={async (skip) => {
            const id = startRun();
            if (!security) await remember(rollout);
            const r = await invoke<RelayResult[]>("release_publish", {
              args: { file, kind, platform, channel: channel.trim(), version: version.trim(), notes, mandatory, minimum_version: minimumVersion.trim(), forced, rollout: ramp, security, expect, allow_lower: allowLower },
              skip,
              run: id,
            }).catch(async (e) => {
              // What is published may have changed since the review opened: the tick is offered again.
              await findHigher();
              throw e;
            });
            toast(releaseToast(version.trim(), channel.trim(), r));
            setFile("");
            // A reviewed proposal is published now: it leaves the relays' list (as the person, when signed in).
            if (fromProposal && r.some((x) => x.ok)) {
              removeProposal(fromProposal).catch((e) => toast(`Published, but its proposal is still in the list. ${e.message}`));
              setFromProposal(null);
            }
            return r;
          }}
        >
          <dl className="grid grid-cols-[140px_1fr] gap-x-4 gap-y-1.5 text-caption">
            {fromProposal && (
              <>
                <dt className="text-muted">Proposal</dt>
                <dd className="text-warn">
                  of {fromProposal.author.name}: the file must have a SHA-256 it names. Those values are the proposer's, not verified
                </dd>
              </>
            )}
            <dt className="text-muted">Release</dt>
            <dd className="font-semibold">
              {APP[kind]} {version.trim()} for {OS[platform]}
            </dd>
            <dt className="text-muted">Channel</dt>
            <dd>{channel.trim()}</dd>
            <dt className="text-muted">File</dt>
            <dd className="break-all font-mono text-footnote">{target}</dd>
            <dt className="text-muted">Flags</dt>
            <dd>{[mandatory && "mandatory", forced && "forced", minimumVersion.trim() && `minimum ${minimumVersion.trim()}`].filter(Boolean).join(", ") || "none"}</dd>
            <dt className="text-muted">Rollout</dt>
            <dd>{rampText(rollout, security)}</dd>
          </dl>
          <p className="mt-3 text-caption text-muted">
            Signed with the update key, then uploaded to each relay (and the CDN, if set up): files first, then the signed release index, the legacy latest.json last. Online devices on the{" "}
            {channel.trim()} channel hear of it within about a minute.
          </p>
          {fromProposal && (
            <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
              <input type="checkbox" className="mt-0.5" checked={fromBuild} onChange={(e) => setFromBuild(e.target.checked)} />
              I took the file from the build run and compared it with the run's SHA256SUMS.
            </label>
          )}
          {higher && (
            <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
              <input type="checkbox" className="mt-0.5" checked={allowLower} onChange={(e) => setAllowLower(e.target.checked)} />
              Publish the lower version: {higher} is published now. Devices that already have it keep it.
            </label>
          )}
        </PublishSheet>
      )}

      <div className="mb-3 mt-10 flex items-center justify-between">
        <div>
          <h2 className="text-headline font-semibold">Releases on the first relay</h2>
          <p className="mt-1 text-caption text-muted">One line per release; open it for its files (installer, signature, disk image, updater archive).</p>
        </div>
        <IconButton label="Refresh" onClick={load}>
          <RefreshCw size={16} />
        </IconButton>
      </div>
      <CleanupSettings onOpen={() => setCleanup(true)} />
      {cleanup && (
        <CleanupSheet
          keepDefault={state.settings.prune?.keep ?? 2}
          onClose={() => {
            setCleanup(false);
            setRound((r) => r + 1);
            load();
          }}
        />
      )}
      <div className="mb-3">
        <ErrorText error={listError} />
      </div>
      <Table head={["", "Release", "Version", "Files", "Size", "Modified", ""]} empty={list && !list.length ? "No releases yet." : false}>
        {groupReleases(list ?? []).map((g) => {
          const [kind, platform] = g.dir.split("/") as [Kind, Platform];
          const isOpen = openGroups.has(g.key);
          const toggle = () => setOpenGroups((o) => (o.has(g.key) ? (o.delete(g.key), new Set(o)) : new Set(o).add(g.key)));
          return (
            <Fragment key={g.key}>
              <tr className="cursor-pointer" onClick={toggle}>
                <td className="w-8">
                  <button aria-label={isOpen ? "Hide files" : "Show files"} aria-expanded={isOpen} className="grid h-7 w-7 place-items-center rounded-md text-muted hover:bg-tile-2" onClick={(e) => (e.stopPropagation(), toggle())}>
                    <ChevronRight size={15} className={`transition-transform ${isOpen ? "rotate-90" : ""}`} />
                  </button>
                </td>
                <td>
                  <ReleaseCell kind={kind} platform={platform} channel={g.channel} />
                </td>
                <td className="font-semibold">{g.version ?? <span className="font-normal text-muted">latest.json (what devices get)</span>}</td>
                <td>{g.files.length}</td>
                <td>{bytes(g.size)}</td>
                <td>{when(g.modified)}</td>
                <td className="w-12">
                  {g.version && (
                    <IconButton label={`Delete release ${g.version}`} onClick={(e) => (e.stopPropagation(), removeGroup(g))}>
                      <Trash2 size={15} />
                    </IconButton>
                  )}
                </td>
              </tr>
              {isOpen &&
                g.files.map((r) => (
                  <tr key={r.path} className="bg-tile-2/50">
                    <td />
                    <td colSpan={2} className="select-text break-all pl-6 font-mono text-footnote">
                      {r.path.split("/").pop()}
                    </td>
                    <td />
                    <td>{bytes(r.size)}</td>
                    <td>{when(r.modified)}</td>
                    <td className="w-12">
                      <IconButton label={`Delete ${r.path}`} onClick={() => remove(r)}>
                        <Trash2 size={15} />
                      </IconButton>
                    </td>
                  </tr>
                ))}
            </Fragment>
          );
        })}
      </Table>
    </>
  );
}

/** The signed release index per channel: rollout progress, halt and resume (docs/updates.md). */
function Rollouts() {
  const { toast } = useApp();
  const [channel, setChannel] = useState("stable");
  const [view, setView] = useState<IndexView | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState("");
  const [results, setResults] = useState<{ title: string; note: string; results: RelayResult[] } | null>(null);
  const load = (ch = channel) => invoke<IndexView>("release_index", { channel: ch.trim() }).then(setView, (e) => setError(e.message));
  const [devices, setDevices] = useState<{ list: Device[]; failed: number } | null>(null);
  const loadDevices = () => api.devices().then((r) => setDevices({ list: r.devices, failed: r.failed.length }), () => setDevices(null));
  useEffect(() => (void load(), void loadDevices()), []);
  const control = async (key: string, action: string, preset?: string) => {
    if (!view) return;
    // The channel of the table the button is in: the field may hold another one by now.
    const ch = view.channel;
    const everyone = action === "ramp" && preset === "now";
    const what = action === "halt" ? "Halt" : action === "resume" ? "Resume" : everyone ? "Everyone now for" : "Restart the rollout of";
    const effect = everyone ? "The release goes to 100 % of the devices at once." : "Halting reaches devices in about 1 minute; devices that installed it keep it.";
    const minimum = action === "halt" ? " A minimum version set in this release no longer blocks older versions while it is halted (apps before 0.6.4 still enforce it); to keep them out, set the minimum version in the policy." : "";
    if (!(await ask(`${everyone ? `Offer ${key} on ${ch} to everyone now` : `${what} ${key} on ${ch}`}? A new signed release index goes to every relay. ${effect}${minimum}`, { title: "Rollout", kind: "warning" }))) return;
    setBusy(key);
    setError(null);
    try {
      const r = await invoke<RelayResult[]>("release_control", { channel: ch, key, action, preset });
      const note = action === "halt" ? haltNote(key, ch) : "";
      if (r.every((x) => x.ok)) toast(`${what} ${key}: done.${note}`);
      else setResults({ title: `${what} ${key}: not on every relay`, note, results: r });
      await load(ch);
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy("");
    }
  };
  return (
    <section className="mb-10">
      <div className="mb-3 flex items-end justify-between gap-4">
        <div>
          <h2 className="text-headline font-semibold">Rollouts</h2>
          <p className="mt-1 text-caption text-muted">
            The signed release index devices follow. Serial {view?.serial ?? "–"}
            {view?.days_left !== undefined && ` · valid for ${view.days_left} more days`}
            {view?.relays.map((r) => ` · ${host(r.server)}: ${r.error ? "error" : (r.serial ?? "none")}`).join("")}
          </p>
          {view?.relays.filter((r) => r.error).map((r) => <ErrorText key={r.server} error={`${host(r.server)}: ${r.error}`} />)}
          {view?.stale && <ErrorText error={`The release index has expired: devices show 'update information is out of date'. ${SERVICE ? "A key holder re-signs it by unlocking the keys on their PC." : "Unlock the keys to re-sign it."}`} />}
          {view?.days_left !== undefined && view.days_left < 7 && !view.stale && <p className="text-caption text-warn">The release index expires in {view.days_left} days; it is re-signed when {SERVICE ? "a key holder unlocks the keys on their PC" : "you unlock the keys"}.</p>}
        </div>
        <div className="flex items-center gap-2">
          <TextField className="w-28" value={channel} onChange={(e) => setChannel(e.target.value)} onKeyDown={(e) => e.key === "Enter" && load()} aria-label="Channel" />
          <IconButton label="Refresh" onClick={() => (load(), loadDevices())}>
            <RefreshCw size={16} />
          </IconButton>
        </div>
      </div>
      <ErrorText error={error} />
      <Table head={["Release", "Version", "Rollout", "Ramp and devices", ...(SERVICE ? [] : [""])]} empty={view && !view.entries.length ? "No signed release index on this channel yet: the next publish creates it." : false}>
        {view?.entries.map((e) => {
          const [kind, platform] = e.key.split("/") as [Kind, Platform];
          const n = devices && adoption(devices.list, e.key, e.version, Date.now() / 1000);
          return (
            <tr key={e.key}>
              <td>
                <ReleaseCell kind={kind} platform={platform} />
              </td>
              <td className="font-semibold">{e.version}</td>
              <td>
                <Badge tone={e.halted ? "danger" : e.percent >= 100 || e.security ? "ok" : "warn"}>{rolloutState(e)}</Badge>
                {e.cdn && <span className="ml-2 text-footnote text-muted">CDN</span>}
              </td>
              <td className="text-footnote text-muted">
                {e.security ? "–" : `${describeRamp(e.steps)} from ${when(e.start)}`}
                {n && (
                  <>
                    <p title="Devices of every channel that checked in during the last 24 hours">
                      {n.on} of {n.of} devices on it or newer (24 h){n.staged > 0 && ` · ${n.staged} staged`}
                      {n.silent > 0 && ` · ${n.silent} too old to report`}
                    </p>
                    {n.failed > 0 && <Badge tone="warn">{n.failed} failed</Badge>}
                    {devices.failed > 0 && <p className="text-warn">Without the devices of {devices.failed} relay{devices.failed === 1 ? "" : "s"}</p>}
                  </>
                )}
              </td>
              {!SERVICE && (
                <td>
                  <div className="flex flex-col items-end gap-1">
                    {e.halted ? (
                      <Button size="sm" disabled={!!busy} onClick={() => control(e.key, "resume")}>
                        Resume
                      </Button>
                    ) : (
                      <Button size="sm" disabled={!!busy} onClick={() => control(e.key, "halt")}>
                        Halt
                      </Button>
                    )}
                    {!e.security && e.percent < 100 && (
                      <Button size="sm" variant="ghost" disabled={!!busy} onClick={() => control(e.key, "ramp", "now")}>
                        Everyone now
                      </Button>
                    )}
                  </div>
                </td>
              )}
            </tr>
          );
        })}
      </Table>
      {results && (
        <Modal onClose={() => setResults(null)} width={560}>
          <h2 className="mb-3 text-headline font-semibold">{results.title}</h2>
          <p className="mb-3 text-caption text-muted">Devices that ask a relay marked failed still get its old release index. Do it again once that relay answers.{results.note}</p>
          <RelayResults results={results.results} ok={() => "Release index updated"} />
          <div className="mt-6 flex justify-end">
            <Button variant="primary" onClick={() => setResults(null)}>
              Done
            </Button>
          </div>
        </Modal>
      )}
      {!SERVICE && <CdnSettings />}
    </section>
  );
}

/** Cloudflare Workers Static Assets for downloads (D1). The token is sealed in the key vault. */
function CdnSettings() {
  const { toast } = useApp();
  const [s, setS] = useState<{ enabled: boolean; base: string; worker: string; credentials: string | null | undefined } | null>(null);
  const [envFile, setEnvFile] = useState("");
  const [pass, setPass] = useState("");
  const [error, setError] = useState<string | null>(null);
  useEffect(() => void invoke<typeof s>("cdn_state").then(setS, () => {}), []);
  if (!s) return null;
  const save = async (enabled: boolean) => {
    setError(null);
    try {
      await invoke("cdn_configure", { enabled, base: s.base.trim(), worker: s.worker.trim(), envFile: envFile.trim() || null, passphrase: pass || null });
      setS(await invoke("cdn_state"));
      setPass("");
      setEnvFile(""); // stored now: the toggle must not re-send the file without the passphrase
      toast(enabled ? "CDN on: the next publish deploys to Cloudflare" : "CDN settings saved");
    } catch (e: any) {
      setError(e.message);
    }
  };
  return (
    <Card className="mt-4">
      <div className="flex items-center justify-between gap-4">
        <div>
          <p className="text-caption font-semibold">Download CDN (Cloudflare Workers, free plan)</p>
          <p className="text-footnote text-muted">
            Each publish deploys the update files (max. 25 MiB each; TetherQS as .gz; larger files, such as the universal Mac builds, go to the relays only) as a new version of the Worker. Devices verify every byte and fall back to the relays. Credentials:{" "}
            {s.credentials ? `account ${s.credentials.slice(0, 6)}…` : "not stored"}
          </p>
        </div>
        <Toggle label="CDN" checked={s.enabled} onChange={(v) => save(v)} />
      </div>
      <div className="mt-3 grid grid-cols-2 gap-x-6 gap-y-3">
        <Label text="Address">
          <TextField value={s.base} placeholder="https://tether-dl.acme.workers.dev" onChange={(e) => setS({ ...s, base: e.target.value })} />
        </Label>
        <Label text="Worker">
          <TextField value={s.worker} placeholder="tether-dl" onChange={(e) => setS({ ...s, worker: e.target.value })} />
        </Label>
        <Label text="Credentials file" hint="cf.env with CLOUDFLARE_API_TOKEN and CLOUDFLARE_ACCOUNT_ID; stored sealed with the key passphrase.">
          <div className="flex gap-2">
            <TextField readOnly aria-label="Credentials file" value={envFile} placeholder="No file chosen" />
            <Button onClick={async () => { const f = await open({ filters: [{ name: "Env file", extensions: ["env", "txt"] }] }); if (typeof f === "string") setEnvFile(f); }}>Choose…</Button>
          </div>
        </Label>
        <Label text="Key passphrase">
          <TextField type="password" autoComplete="current-password" value={pass} onChange={(e) => setPass(e.target.value)} />
        </Label>
      </div>
      <ErrorText error={error} />
      <div className="mt-3 flex justify-end">
        <Button onClick={() => save(s.enabled)}>Save</Button>
      </div>
    </Card>
  );
}
