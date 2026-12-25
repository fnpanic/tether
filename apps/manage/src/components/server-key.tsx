// Keys › Server key: what the relays serve and the guided rotation (docs/key-rotation.md).
import { useCallback, useEffect, useState } from "react";
import { ask, open } from "@tauri-apps/plugin-dialog";
import { Check } from "lucide-react";
import { useApp } from "../App";
import { api, host, inTauri, invoke, type Device, type RelayResult } from "../lib/ipc";
import { againList, announceList, confirmed, currentKey, fromProblem, HELM_RETIRE, helmSwitch, isKey, newest, notSwitched, retireList, retireCommands, step, switchCommands, type LiveKeys, type Rotation, type Step } from "../lib/serverkeys";
import { PublishSheet } from "./publish";
import { Badge, Button, CopyButton, CopyField, ErrorText, Label, StatusDot, TextField } from "./ui";

const short = (k?: string) => (k ? `${k.slice(0, 8)}…` : "");

function Commands({ text, label }: { text: string; label: string }) {
  return (
    <div className="flex items-start gap-2 rounded-xl border border-hairline bg-parchment py-2 pl-3 pr-1">
      <pre className="min-w-0 flex-1 select-text overflow-x-auto whitespace-pre font-mono text-footnote">{text}</pre>
      <CopyButton text={text} label={label} />
    </div>
  );
}

/** How many devices active in the last 24 h applied list `serial`; refreshes every 30 s. */
function Confirmations({ serial }: { serial: number }) {
  const [devices, setDevices] = useState<Device[] | null>(null);
  useEffect(() => {
    const load = () => api.devices().then((r) => setDevices(r.devices), () => {});
    load();
    const t = window.setInterval(load, 30_000);
    return () => clearInterval(t);
  }, [serial]);
  if (!devices) return <p className="text-caption text-muted">Reading devices…</p>;
  const { done, of } = confirmed(devices, serial);
  return (
    <div className="rounded-xl bg-parchment p-3" data-testid="sk-confirmed">
      <p className="text-callout font-semibold">
        {done} of {of} devices active in the last 24 h have key list {serial}
      </p>
      {of > 0 && (
        <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-hairline" aria-hidden>
          <div className="h-full origin-left rounded-full bg-accent transition-transform" style={{ transform: `scaleX(${done / of})` }} />
        </div>
      )}
      <p className="mt-2 text-footnote text-muted">
        Devices fetch the list with every policy check (policy.refresh-minutes, or every minute with Fast apply). Versions before key rotation never report one; they stop working after the switch. Updates every 30 s.
      </p>
    </div>
  );
}

/** Which key each relay's hbbs signs with; phase 2 is done when every one shows the new key. */
function Signing({ relays, to }: { relays: LiveKeys[]; to?: string }) {
  return (
    <ul className="flex flex-col gap-1.5" data-testid="sk-signing">
      {relays.map((r) => (
        <li key={r.server} className="flex flex-wrap items-center gap-2 text-caption">
          <StatusDot tone={r.signing === to ? "ok" : r.signing ? "warn" : "danger"} />
          <span className="font-semibold">{host(r.server)}</span>
          {r.signing ? (
            <span className={r.signing === to ? "text-muted" : "text-danger"}>{r.signing === to ? "signs with the new key" : `still signs with ${short(r.signing)}`}</span>
          ) : (
            <span className="text-danger">{r.signing_note ?? "cannot tell which key it signs with"}</span>
          )}
        </li>
      ))}
    </ul>
  );
}

/** The private key file on this PC: a warning and a way to delete it. */
function KeyFiles({ folder, onDeleted, run }: { folder: string; onDeleted: () => Promise<void>; run: (f: () => Promise<unknown>) => Promise<void> }) {
  return (
    <div className="flex flex-wrap items-center gap-3 rounded-xl border border-warn/60 p-3 text-caption" role="alert" data-testid="sk-keyfiles">
      <p className="min-w-0 flex-1">
        <b>{folder}</b> holds <code className="font-mono">id_ed25519</code>, the server's <b>private</b> key (only your user account can open it). Whoever has it can impersonate the relays. Delete it
        once it is installed on every relay.
      </p>
      <Button variant="danger" size="sm" onClick={() => run(async () => { await invoke("serverkeys_delete_files", { folder }); await onDeleted(); })}>
        Delete key files
      </Button>
    </div>
  );
}

const STEPS: { id: Step; title: string }[] = [
  { id: "generate", title: "Generate the new key" },
  { id: "announce", title: "Announce it to the devices" },
  { id: "switch", title: "Switch the relays to the new key" },
  { id: "retire", title: "Retire the old key on the devices" },
  { id: "relays", title: "Stop accepting the old key on the relays" },
];

export function ServerKey() {
  const { state, reload, toast } = useApp();
  const [relays, setRelays] = useState<LiveKeys[] | null>(null);
  const [rot, setRot] = useState<Rotation>({});
  const [current, setCurrent] = useState("");
  const [pass, setPass] = useState("");
  const [expiry, setExpiry] = useState("");
  const [sheet, setSheet] = useState<"announce" | "retire" | "again" | null>(null);
  const [checked, setChecked] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The last publish could not compare the list with the relays' signing keys (none told).
  const [unchecked, setUnchecked] = useState(false);

  const load = useCallback(async () => {
    try {
      const r = await invoke<{ relays: LiveKeys[]; rotation: Rotation }>("serverkeys_live");
      setRelays(r.relays);
      setRot(r.rotation ?? {});
    } catch (e: any) {
      setError(e.message);
    }
  }, []);
  useEffect(() => void load(), [load]);

  const live = newest(relays ?? []);
  const at = step(rot, live);
  const index = STEPS.findIndex((s) => s.id === at);
  const save = async (r: Rotation) => {
    await invoke("serverkeys_rotation_set", { rotation: r });
    setRot(r);
  };
  const run = async (f: () => Promise<unknown>) => {
    setError(null);
    try {
      await f();
    } catch (e: any) {
      setError(e.message);
    }
  };
  // What the relays sign with, not the list's first key: after a cancelled rotation they differ.
  const fromLive = currentKey(relays ?? [], live);
  const fromError = isKey(current || fromLive) || !(current || fromLive) ? fromProblem(current || fromLive, relays ?? []) : null;
  const pending = notSwitched(relays ?? [], rot.to);
  const again = againList(relays ?? []);
  // The list the sheet shows is the list that is published (expiry included).
  const list = sheet === "announce" ? announceList(rot, expiry ? Math.floor(new Date(expiry).getTime() / 1000) : undefined) : sheet === "retire" ? retireList(rot) : (again ?? []);
  const cancel = async () => {
    const using = (relays ?? []).filter((r) => rot.to && r.signing === rot.to).map((r) => host(r.server));
    if (using.length && inTauri && !(await ask(`${using.join(", ")} already sign${using.length === 1 ? "s" : ""} with the new key ${short(rot.to)}. Cancelling does not switch ${using.length === 1 ? "it" : "them"} back; the next rotation then starts from that key. Cancel the rotation?`, { title: "Cancel rotation", kind: "warning" }))) return;
    await save({});
  };
  const filesDeleted = async () => {
    await save({ ...rot, files: undefined });
    toast("Key files deleted");
  };
  const from = rot.from ?? (current || fromLive);

  const publish = async (keys: ReturnType<typeof retireList>, skip: string[]): Promise<RelayResult[]> => {
    const r = await invoke<{ serial: number; relays: RelayResult[]; signing_checked?: boolean }>("serverkeys_publish", { keys, skip });
    setUnchecked(r.signing_checked === false);
    await load();
    return r.relays;
  };

  return (
    <section className="rounded-2xl border border-hairline bg-tile p-6" aria-label="Server key">
      <h2 className="text-headline font-semibold">Server key</h2>
      <p className="mb-3 mt-1 text-caption text-muted">
        hbbs and hbbr sign device identities with the server key (<code className="font-mono">/var/lib/tether/id_ed25519</code>). Devices trust the key built into them
        (<code className="font-mono">TETHER_PUB_KEY</code>) until a server key list signed with the admin key replaces it. Rotating the key needs no reinstall.
      </p>

      <h3 className="mb-2 text-caption font-semibold">Key list on the relays</h3>
      {!relays ? (
        <p className="text-caption text-muted">Checking the relays…</p>
      ) : (
        <ul className="flex flex-col gap-1.5" data-testid="sk-relays">
          {relays.map((r) => (
            <li key={r.server} className="flex flex-wrap items-center gap-2 text-caption">
              <StatusDot tone={!r.reachable ? "danger" : r.verified ? (r.serial === live?.serial ? "ok" : "warn") : r.serial != null ? "danger" : "muted"} />
              <span className="font-semibold">{host(r.server)}</span>
              {r.verified ? (
                <>
                  <span className="text-muted">serial {r.serial}</span>
                  {r.keys?.map((k, i) => (
                    <Badge key={k.key} tone={i === 0 ? "ink" : "muted"} title={k.key}>
                      {short(k.key)}
                      {i === 0 ? " · presented" : ""}
                      {k.expires ? ` · until ${new Date(k.expires * 1000).toLocaleDateString()}` : ""}
                    </Badge>
                  ))}
                  {r.serial !== live?.serial && <Badge tone="warn">Behind</Badge>}
                  {r.previous_key && <Badge tone="warn">Signed with a previous admin key</Badge>}
                </>
              ) : (
                <span className={r.reachable && r.serial == null ? "text-muted" : "text-danger"}>{r.note}</span>
              )}
            </li>
          ))}
        </ul>
      )}
      {again && (
        <div className="mt-3 flex flex-wrap items-center gap-3">
          <p className="min-w-0 flex-1 text-caption text-warn">This list was signed with a previous admin key. Apps built with only the present key refuse it: publish it again with the present key.</p>
          <Button size="sm" variant="primary" onClick={() => (setChecked(false), setSheet("again"))}>
            Publish this list again…
          </Button>
        </div>
      )}
      {relays && !live && <p className="mt-2 text-caption text-muted">No list published: devices trust only the key they were built with.</p>}

      <h3 className="mb-3 mt-6 text-caption font-semibold">Rotate the server key</h3>
      <ol className="flex flex-col gap-4" data-testid="sk-steps" data-step={at}>
        {STEPS.map((s, i) => {
          const done = at === "done" || i < index;
          const now = s.id === at;
          return (
            <li key={s.id} className={`rounded-xl border p-4 ${now ? "border-accent/60" : "border-hairline"} ${!now && !done ? "opacity-60" : ""}`} data-testid={`sk-step-${s.id}`}>
              <p className="flex items-center gap-2 text-callout font-semibold">
                <span className={`grid h-5 w-5 place-items-center rounded-full text-footnote ${done ? "bg-ok text-canvas" : now ? "bg-accent text-on-accent" : "bg-hairline"}`}>{done ? <Check size={12} /> : i + 1}</span>
                {s.title}
              </p>
              {now && s.id === "generate" && (
                <div className="mt-3 flex flex-col gap-3">
                  <Label text="Current server public key" hint="The key the installed apps were built with (TETHER_PUB_KEY, /var/lib/tether/id_ed25519.pub on the relays).">
                    <TextField value={current || fromLive} onChange={(e) => setCurrent(e.target.value.trim())} placeholder="base64, 44 characters" className="font-mono" />
                  </Label>
                  <ErrorText error={fromError} />
                  <div className="flex items-end gap-2">
                    <Label text="Passphrase" hint="The new private key is sealed into the key file with it.">
                      <TextField type="password" autoComplete="current-password" value={pass} onChange={(e) => setPass(e.target.value)} />
                    </Label>
                    <Button
                      variant="primary"
                      disabled={!isKey(current || fromLive) || !!fromError || !pass}
                      onClick={() =>
                        run(async () => {
                          const to = await invoke<string>("serverkeys_generate", { passphrase: pass });
                          setPass("");
                          await save({ from: current || fromLive, to });
                          await reload();
                          toast("New server key generated and sealed");
                        })
                      }
                    >
                      Generate new key
                    </Button>
                  </div>
                </div>
              )}
              {now && s.id === "announce" && (
                <div className="mt-3 flex flex-col gap-3">
                  <p className="text-caption text-muted">
                    Publishes the list <b>current {short(rot.from)}</b> + <b>new {short(rot.to)}</b>. Devices keep presenting the current key and start to trust the new one. Nothing changes for them yet.
                  </p>
                  <CopyField label="new server public key" value={rot.to ?? ""} />
                  <Label text="Old key stops being trusted on (optional)" hint="Devices then drop it at that time even if they miss the last step. Switch the relays before this date.">
                    <TextField type="date" min={new Date(Date.now() + 86_400_000).toISOString().slice(0, 10)} value={expiry} onChange={(e) => setExpiry(e.target.value)} className="max-w-[220px]" />
                  </Label>
                  <div>
                    <Button variant="primary" onClick={() => setSheet("announce")}>
                      Publish key list…
                    </Button>
                  </div>
                </div>
              )}
              {now && s.id === "switch" && live && (
                <div className="mt-3 flex flex-col gap-3">
                  <Confirmations serial={live.serial} />
                  <p className="text-caption text-muted">
                    When enough devices have the list: install the new key on every relay, one at a time. hbbs and hbbr then sign with the new key and still accept the old one. Devices without the list stop
                    connecting until they fetch it. Copy <code className="font-mono">server/rotate-key.sh</code> next to the key files and run the commands in that folder.
                  </p>
                  <div>
                    <Button
                      onClick={() =>
                        run(async () => {
                          const folder = await open({ directory: true, title: "Folder for id_ed25519 and id_ed25519.pub" });
                          if (typeof folder !== "string") return;
                          await invoke("serverkeys_save_files", { public: rot.to, folder });
                          await save({ ...rot, files: folder });
                          toast("Key files saved. Delete them after installing.");
                        })
                      }
                    >
                      Save key files…
                    </Button>
                  </div>
                  <p className="text-caption text-muted">Put your login name on the relays for USER.</p>
                  <Commands label="relay commands" text={switchCommands(state.servers)} />
                  <p className="text-footnote text-muted">Kubernetes (Helm):</p>
                  <Commands label="Helm command" text={helmSwitch(rot.from ?? "")} />
                  <p className="text-caption text-muted">
                    From now on build new installers with <code className="font-mono">TETHER_PUB_KEY={rot.to}</code>.
                  </p>
                  {rot.files && <KeyFiles folder={rot.files} onDeleted={filesDeleted} run={run} />}
                  <p className="text-caption font-semibold">Key each relay signs with</p>
                  <Signing relays={relays ?? []} to={rot.to} />
                  <div className="flex flex-wrap items-center gap-2">
                    <Button variant="primary" disabled={!relays || pending.length > 0} onClick={() => run(() => save({ ...rot, switched: true }))}>
                      Every relay is switched
                    </Button>
                    <Button onClick={() => run(load)}>Check again</Button>
                    {relays && pending.length > 0 && <span className="text-caption text-muted">Waiting for {pending.map((r) => host(r.server)).join(", ")}.</span>}
                  </div>
                </div>
              )}
              {now && s.id === "retire" && (
                <div className="mt-3 flex flex-col gap-3">
                  {rot.files && <KeyFiles folder={rot.files} onDeleted={filesDeleted} run={run} />}
                  <p className="text-caption text-muted">Publishes a list with only the new key. Devices present the new key and stop trusting the old one.</p>
                  <div>
                    <Button variant="primary" onClick={() => setSheet("retire")}>
                      Publish list without the old key…
                    </Button>
                  </div>
                </div>
              )}
              {now && s.id === "relays" && live && (
                <div className="mt-3 flex flex-col gap-3">
                  <Confirmations serial={live.serial} />
                  <p className="text-caption text-muted">When enough devices have this list, stop accepting the old key on every relay. Devices that still present it get "Server key mismatch" until they fetch the list.</p>
                  <p className="text-caption text-muted">Put your login name on the relays for USER.</p>
                  <Commands label="relay commands" text={retireCommands(state.servers)} />
                  <Commands label="Helm command" text={HELM_RETIRE} />
                  <div>
                    <Button variant="primary" onClick={() => run(() => save({ ...rot, retired: true }))}>
                      Every relay is done
                    </Button>
                  </div>
                </div>
              )}
            </li>
          );
        })}
      </ol>
      {at === "done" && (
        <div className="mt-4 flex flex-wrap items-center gap-3 text-caption" data-testid="sk-done">
          <span>
            Rotation finished. Current key <code className="font-mono">{short(rot.to)}</code>.
          </span>
          <Button size="sm" onClick={() => run(() => save({}))}>
            Start another rotation
          </Button>
        </div>
      )}
      {at !== "generate" && at !== "done" && (
        <p className="mt-3 text-footnote text-muted">
          Rotating {short(from)} → {short(rot.to)}.{" "}
          <button className="underline" onClick={() => run(cancel)}>
            Cancel rotation
          </button>{" "}
          (the generated key stays in the key file).
        </p>
      )}
      <div className="mt-3">
        <ErrorText error={error} />
      </div>
      {sheet && (
        <PublishSheet
          title={sheet === "announce" ? "Publish key list: current + new" : sheet === "retire" ? "Publish key list: new key only" : "Publish the key list again"}
          action="Publish"
          blocked={sheet === "again" && (!checked || !list.length)}
          onClose={() => setSheet(null)}
          run={(skip) => publish(list, skip)}
          after={(r) =>
            r.some((x) => x.ok) && (
              <p className="mt-4 text-caption text-muted">
                Devices pick it up with their next policy check.
                {unchecked && " No relay told which key it signs with, so the list could not be checked against it."}
              </p>
            )
          }
        >
          <ul className="flex flex-col gap-1.5 text-caption">
            {list.map((k, i) => (
              <li key={k.key} className="flex flex-wrap items-center gap-2">
                <Badge tone={i === 0 ? "ink" : "muted"}>{i === 0 ? "presented" : "trusted"}</Badge>
                <code className="font-mono">{k.key}</code>
                {sheet !== "again" && (k.key === rot.from ? "current" : "new")}
                {sheet === "again" && (relays ?? []).some((r) => r.signing === k.key) && "a relay signs with it"}
                {!!k.expires && <span className="text-muted">· trusted until {new Date(k.expires * 1000).toLocaleDateString()}</span>}
              </li>
            ))}
          </ul>
          {sheet === "again" && (
            <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
              <input type="checkbox" className="mt-0.5" checked={checked} onChange={(e) => setChecked(e.target.checked)} />
              I checked that every key above is a key of my relays: anyone who has the previous admin key could have changed the list.
            </label>
          )}
        </PublishSheet>
      )}
    </section>
  );
}
