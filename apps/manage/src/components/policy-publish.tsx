// The persistent policy bar (draft vs live) and the policy publish sheet.
import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { useApp } from "../App";
import { api, host, invoke, midnight, SERVICE, SIGN_ON_PC, type Change, type Device, type RelayResult } from "../lib/ipc";
import { liveCount, liveLine, noRelay, unchecked } from "../lib/live";
import { ChangeList, PublishSheet, RelayResults, useLiveChanged } from "./publish";
import { ProposeSheet, removeProposal, StaleTick } from "./proposals";
import { Badge, Button, IconButton, Modal, StatusDot } from "./ui";

export function PolicyBar() {
  const { live, liveError, changes, split, comparedWith, dirty, invalid, publish, go, reloadLive, can, draft, draftBase, draftStale, draftReady, draftError, saveError, draftElsewhere, loadDraft, access } = useApp();
  const [synced, setSynced] = useState<RelayResult[] | null>(null);
  const [proposing, setProposing] = useState(false);
  const [busy, setBusy] = useState(false);
  const { on, of } = liveCount(live);
  const behind = live?.serial != null && on < of;
  const line = liveLine(live, liveError);

  const sync = async () => {
    setBusy(true);
    try {
      setSynced(await invoke<RelayResult[]>("policy_sync"));
    } catch (e: any) {
      setSynced([{ server: "", ok: false, error: e.message, detail: null }]);
    } finally {
      setBusy(false);
      reloadLive();
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-x-4 gap-y-2 border-b border-hairline bg-parchment/60 px-8 py-2.5 text-caption" role="status" aria-label="Policy state">
      {draftElsewhere && (
        <p role="alert" className="flex w-full flex-wrap items-center gap-3 text-danger">
          <span className="min-w-0 flex-1">{saveError} What you changed here since then is not saved. It stays on screen until you load the draft again.</span>
          <Button size="sm" onClick={loadDraft}>
            Load it again
          </Button>
        </p>
      )}
      {saveError && !draftElsewhere && (
        <p role="alert" className="w-full text-danger">
          Could not save the draft: {saveError}. Your changes are lost when {SERVICE ? "you close this page" : "Tether Manage closes"}. The next change tries again.
        </p>
      )}
      {draftReady && invalid && <p role="alert" className="w-full text-danger">Not publishable: {invalid}</p>}
      <span className="flex items-center gap-2">
        <StatusDot tone={!draftReady ? (draftError && !noRelay(draftError) ? "danger" : "muted") : invalid ? "danger" : dirty ? "warn" : "ok"} />
        <span className="font-semibold">{!draftReady ? (noRelay(draftError) ? "No policy draft yet" : draftError ? "No draft: it could not be loaded" : "Loading the draft…") : invalid ? "Draft is not publishable" : dirty ? `Draft has ${changes.length} change${changes.length === 1 ? "" : "s"}` : "Draft matches the live policy"}</span>
      </span>
      <span className="h-4 w-px bg-hairline" aria-hidden />
      <span className="flex items-center gap-2">
        <StatusDot tone={line.tone} />
        <span title={liveError ?? undefined}>
          {line.text}
          {/* A later check failed: the value shown is from the check before. */}
          {live && liveError && <span className="text-danger"> (earlier check; checking again failed: {liveError})</span>}
        </span>
      </span>
      {live?.unconfigured.map((h) => (
        <button key={h} onClick={() => go("home")} title={`The policy sends devices to this relay, but Tether Manage does not publish to it.${SERVICE ? "" : " Add it on Status and relays."}`}>
          <Badge tone="warn">{h} not in the relay list</Badge>
        </button>
      ))}
      {split.map((s) => (
        <span key={s.server} title="Two key holders published at the same time. Review and publish: that brings every relay to one policy.">
          <Badge tone="warn">{host(s.server)} serves another policy with the same serial</Badge>
        </span>
      ))}
      {live?.previous_key && (
        <span title="Apps built with the present key refuse it. Review and publish it again.">
          <Badge tone="warn">Signed with a previous admin key</Badge>
        </span>
      )}
      <span className="ml-auto" />
      {behind && !split.length && can("sign") && (
        <Button size="sm" variant="secondary" disabled={busy} onClick={sync}>
          {busy ? "Updating…" : `Bring ${of - on} relay${of - on === 1 ? "" : "s"} up to date`}
        </Button>
      )}
      <IconButton label="Check the live policy again" onClick={reloadLive} className="h-8 w-8">
        <RefreshCw size={14} />
      </IconButton>
      <Button size="sm" variant="ghost" onClick={() => go("policy")}>
        Review
      </Button>
      {can("sign") ? (
        <Button size="sm" variant="primary" disabled={(!dirty && !split.length && !live?.previous_key) || !!invalid} onClick={publish} title={invalid ?? undefined}>
          Publish…
        </Button>
      ) : can("propose-policy") ? (
        <Button size="sm" variant="primary" disabled={!dirty || !!invalid} onClick={() => setProposing(true)} title={invalid ?? "Stored for a key holder to sign and publish"}>
          Propose…
        </Button>
      ) : SERVICE && access.roles.includes("key-holder") ? (
        <span className="text-muted">{SIGN_ON_PC}</span>
      ) : (
        <span className="text-muted" title="Your Tether Manage role reads the policy. A policy editor proposes changes; a key holder publishes them.">
          Read only
        </span>
      )}
      {proposing && <ProposeSheet kind="policy" doc={draft} base={draftBase} stale={draftStale} check={reloadLive} pending={(comparedWith[0] ?? null) !== (live?.bundle ?? null)} unread={liveError ?? unchecked(live)} changes={changes.map((c) => c.text)} onClose={() => setProposing(false)} />}
      {synced && (
        <Modal
          onClose={() => setSynced(null)}
          title={<h2 className="text-headline font-semibold">Relays brought up to date</h2>}
          footer={
            <div className="flex justify-end">
              <Button variant="primary" onClick={() => setSynced(null)}>
                Done
              </Button>
            </div>
          }
        >
          <RelayResults results={synced.filter((r) => r.server)} />
          {synced.some((r) => !r.server) && <p className="text-caption text-danger">{synced.find((r) => !r.server)?.error}</p>}
        </Modal>
      )}
    </div>
  );
}

export function PolicyPublish({ onClose }: { onClose: () => void }) {
  const { draft, setDraft, draftStale, changes, split, comparedWith, live, state, reloadLive, go, reviewing, setReviewing, toast } = useApp();
  const [serial, setSerial] = useState<number | null>(null);
  const missing = live?.unconfigured ?? [];
  const mustTick = [...changes, ...split.flatMap((s) => s.changes)].some((c) => c.confirm);
  const [ticked, setTicked] = useState(false);
  const [staleOk, setStaleOk] = useState(false);
  // Signed with a previous admin key: whoever still has that key could have written it, so every rule is listed.
  const previous = !!live?.previous_key;
  const [all, setAll] = useState<Change[] | null>(null);
  const [checked, setChecked] = useState(false);
  useEffect(() => {
    setChecked(false);
    if (previous) invoke<Change[]>("policy_diff", { from: null, to: draft }).then(setAll, () => setAll(null));
  }, [previous, draft]);
  // null: the check is still running.
  const [minimum, setMinimum] = useState<string[] | null>(null);
  const compared = JSON.stringify(comparedWith);
  const { notice } = useLiveChanged("policy", comparedWith[0]?.serial, compared);
  // Another key holder may have published since the last check.
  useEffect(() => void reloadLive(), []);
  // A tick covers only the changes it was set for.
  useEffect(() => (setTicked(false), setStaleOk(false)), [compared]);
  useEffect(() => {
    invoke<string[]>("policy_minimum_check", { bundle: draft }).then(setMinimum, (e) => setMinimum([`Could not check the minimum version: ${e.message}`]));
  }, [draft]);

  const run = async (skip: string[]) => {
    const r = await api.publish(draft, skip, comparedWith).catch(async (e) => {
      setTicked(false);
      setStaleOk(false);
      await reloadLive();
      throw e;
    });
    setSerial(r.serial);
    // A reviewed proposal is published now: it leaves the relays' list.
    if (reviewing?.kind === "policy" && r.relays.some((x) => x.ok)) {
      removeProposal(reviewing).catch((e) => toast(`Published, but its proposal is still in the list. ${e.message}`));
      setReviewing(null);
    }
    setDraft({ ...draft, serial: r.serial, issued_at: Math.floor(Date.now() / 1000) }, r.hash);
    reloadLive();
    return r.relays;
  };

  return (
    <PublishSheet
      title="Publish policy"
      action="Publish"
      blocked={(mustTick && !ticked) || (draftStale && !staleOk) || (previous && (!all || !checked)) || !!notice || !minimum}
      run={run}
      onClose={onClose}
      after={() => serial != null && <Adoption serial={serial} />}
      warning={
        <>
        {!minimum && <p className="mb-2 text-caption text-muted">Checking the minimum version…</p>}
        {minimum?.map((m) => (
          <p key={m} className="mb-2 text-caption text-warn">
            {m}
          </p>
        ))}
        {missing.length > 0 && (
          <div className="rounded-xl border border-warn/60 p-3 text-caption">
            <p className="font-semibold text-warn">
              {missing.length === 1 ? `${missing[0]} is a relay of this policy but not in Tether Manage's relay list.` : `${missing.join(", ")} are relays of this policy but not in Tether Manage's relay list.`}
            </p>
            <p className="mt-1 text-muted">
              This publishes only to {state.servers.map(host).join(", ")}. Devices that use the other relay keep the old policy. Add it first.
            </p>
            <Button
              size="sm"
              className="mt-2"
              onClick={() => {
                onClose();
                go("home");
              }}
            >
              Open Status and relays
            </Button>
          </div>
        )}
        </>
      }
    >
      {notice}
      <p className="mb-2 text-caption text-muted">
        {changes.length} change{changes.length === 1 ? "" : "s"} compared with the live policy{comparedWith.length ? ` (serial ${comparedWith[0].serial})` : ""}:
      </p>
      <ChangeList changes={changes} />
      {split.map((s) => (
        <div key={s.server} className="mt-4">
          <p className="mb-2 text-caption text-warn">{host(s.server)} serves another policy with the same serial (two key holders published at the same time). Publishing replaces it. Compared with that one:</p>
          <ChangeList changes={s.changes} />
        </div>
      ))}
      {previous && (
        <div className="mt-4">
          <p className="mb-2 text-caption text-warn">The live policy was signed with a previous admin key. This publishes it with the present key. Everything it contains:</p>
          <ChangeList changes={all ?? []} empty={all ? "No rules." : "Reading the policy…"} />
          <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
            <input type="checkbox" className="mt-0.5" checked={checked} onChange={(e) => setChecked(e.target.checked)} />
            I checked every rule above: anyone who has the previous key could have changed them.
          </label>
        </div>
      )}
      {draftStale && <StaleTick what={reviewing?.kind === "policy" ? "proposal" : "draft"} checked={staleOk} onChange={setStaleOk} />}
      {mustTick && (
        <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
          <input type="checkbox" className="mt-0.5" checked={ticked} onChange={(e) => setTicked(e.target.checked)} />
          I checked the relay servers and the minimum version above: devices connect through these servers, and versions below the minimum cannot start or accept sessions. Windows computers that only run Tether's service update themselves from version 0.7.0 on; update older ones and Macs first.
        </label>
      )}
    </PublishSheet>
  );
}

/** How many recently active devices already report the new serial; refreshes every 30 s for 10 min. */
function Adoption({ serial }: { serial: number }) {
  const { live } = useApp();
  const [devices, setDevices] = useState<Device[] | null>(null);
  const [at, setAt] = useState<Date | null>(null);
  useEffect(() => {
    const start = Date.now();
    const load = () =>
      api.devices().then(
        (r) => {
          setDevices(r.devices);
          setAt(new Date());
        },
        () => {},
      );
    load();
    const t = window.setInterval(() => (Date.now() - start > 10 * 60_000 ? clearInterval(t) : load()), 30_000);
    return () => clearInterval(t);
  }, [serial]);

  const eff = Object.fromEntries((live?.effective.technician ?? []).map((r) => [r.id, r.value]));
  const minutes = eff["policy.refresh-minutes"] || "15";
  const fast = eff["policy.fast-apply"] === "Y";
  const since = Math.min(midnight(), Math.floor(Date.now() / 1000) - 86400);
  const recent = (devices ?? []).filter((d) => d.last_seen >= since);
  const done = recent.filter((d) => d.serial >= serial).length;

  return (
    <div className="mt-5 rounded-2xl bg-parchment p-4">
      <p className="text-callout font-semibold">
        {devices ? `${done} of ${recent.length} devices active in the last 24 h run serial ${serial}` : "Reading devices…"}
      </p>
      {devices && recent.length > 0 && (
        <div className="mt-2 h-1.5 overflow-hidden rounded-full bg-hairline" aria-hidden>
          <div className="h-full origin-left rounded-full bg-accent transition-transform" style={{ transform: `scaleX(${done / recent.length})` }} />
        </div>
      )}
      <p className="mt-3 text-caption text-muted">
        {fast
          ? "Fast apply is on: devices pick the policy up within about a minute."
          : `Devices pick it up within ${minutes} minutes (policy.refresh-minutes). For a rollout you watch live, turn on Fast apply (policy.fast-apply, checks every minute), publish, and turn it off again afterwards.`}{" "}
        On one device, <code className="font-mono">tether --policy-refresh</code> applies it at once.
      </p>
      <p className="mt-2 text-footnote text-muted">Updates every 30 s for 10 minutes{at ? ` · last ${at.toLocaleTimeString()}` : ""}</p>
    </div>
  );
}
