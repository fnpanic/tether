// Proposals (design 12.4): the list a key holder reviews (author, time, note, stale where the
// relays serve something else now) and the sheet in which a policy editor or publisher stores one.
import { useEffect, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { useApp, type Proposal } from "../App";
import { ago, host, inTauri, invoke, SERVICE, SIGN_ON_PC, visible, when, type RelayResult } from "../lib/ipc";
import { RelayResults } from "./publish";
import { Badge, Button, ErrorText, Label, Modal, TextArea } from "./ui";

export function useProposals(kind: Proposal["kind"], enabled: boolean) {
  const [list, setList] = useState<Proposal[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const load = () => {
    if (!enabled) return;
    invoke<{ proposals: Proposal[]; failed: string[] }>("proposals_list", { kind }).then(
      (r) => {
        // A relay names a damaged file by its id alone.
        setList(r.proposals.map((p) => (p.author ? { ...p, kind } : { ...p, kind, unreadable: true, author: { name: "", key_fingerprint: "" }, note: "", stale: [] })));
        setError(r.failed.length ? r.failed.join("; ") : null);
      },
      (e) => setError(e.message),
    );
  };
  useEffect(load, [kind, enabled]);
  return { list, error, load };
}

/** Throws what stays: a relay's refusal comes in its result. */
export async function removeProposal(p: Proposal) {
  const all = await invoke<RelayResult[]>("proposal_delete", { kind: p.kind, ids: p.ids });
  // 404: already gone there.
  const left = all.filter((r) => !r.ok && !r.error?.includes("HTTP 404"));
  if (left.length) throw new Error(`Not removed: ${left.map((r) => `${host(r.server)}: ${r.error}`).join("; ")}`);
}

/** Fingerprints as relays write them (hex) and as people read them (upper case, in groups). */
const plain = (fp: string) => fp.replace(/-/g, "").toLowerCase();

/** The proposals of one kind. `review`: what a key holder does with one (load it to sign). `start`:
 *  loads one as the own draft, with what it was started from; `dirty`: that replaces changes. */
export function Proposals({ kind, list, error, reload, review, start, dirty }: { kind: Proposal["kind"]; list: Proposal[] | null; error: string | null; reload: () => void; review?: (p: Proposal) => void; start?: (p: Proposal) => void; dirty?: boolean }) {
  const { state, toast, can, access } = useApp();
  const [notRemoved, setNotRemoved] = useState<string | null>(null);
  if (!list?.length && !error && !notRemoved) return null;
  const me = state.signin.signed_in ? state.signin : null;
  const mine = (a: Proposal["author"]) => !!me && ((!!me.upn && a.upn === me.upn) || (!!me.key && plain(a.key_fingerprint) === plain(me.key)));
  const startFrom = async (p: Proposal) => {
    if (dirty && inTauri && !(await ask(`Start from the proposal of ${visible(p.author.name)}? It replaces the unpublished changes in your draft.`, { title: "Start from this", kind: "warning" }))) return;
    start!(p);
    toast(`The proposal of ${visible(p.author.name)} is your draft now. Change it and propose it again.`);
  };
  return (
    <section className="mb-6 rounded-xl border border-hairline p-4" aria-label={`${kind} proposals`}>
      <h2 className="text-callout font-semibold">Proposals waiting for a key holder</h2>
      {SERVICE && access.roles.includes("key-holder") && <p className="text-caption text-muted">{SIGN_ON_PC}</p>}
      <ErrorText error={error} />
      <ErrorText error={notRemoved} />
      <ul className="mt-2 flex flex-col gap-2">
        {list?.map((p) => (
          <li key={Object.values(p.ids).join()} className="flex flex-wrap items-center gap-x-3 gap-y-1 text-caption">
            <span className="font-semibold">{p.unreadable ? "Unreadable proposal" : visible(p.author.name)}</span>
            <span className="text-muted" title={p.unreadable ? undefined : when(p.created)}>
              {p.unreadable ? `on ${p.relays.map(host).join(", ")}` : ago(p.created)}
            </span>
            {p.serial != null && <Badge tone="muted">based on serial {p.serial}</Badge>}
            {p.stale.length > 0 && (
              <Badge tone="warn" title="These relays serve something else than what the proposal was started from: publishing it can undo a newer change. Review it against what is live now.">
                stale on {p.stale.map(host).join(", ")}
              </Badge>
            )}
            {mine(p.author) && <Badge tone="muted">yours</Badge>}
            {p.note && <span className="w-full select-text text-muted">“{visible(p.note)}”</span>}
            <span className="ml-auto flex gap-2">
              {review && !p.unreadable && (
                <Button size="sm" variant="primary" onClick={() => review(p)}>
                  Review…
                </Button>
              )}
              {start && !review && !p.unreadable && can(kind === "team" ? "propose-team" : "propose-policy") && (
                <Button size="sm" onClick={() => startFrom(p)}>
                  Start from this
                </Button>
              )}
              {/* The relays let nobody else. */}
              {(mine(p.author) || can("sign") || access.roles.includes("key-holder")) && (
                <Button
                  size="sm"
                  variant="ghost"
                  onClick={() =>
                    removeProposal(p)
                      .then(
                        () => setNotRemoved(null),
                        (e) => setNotRemoved(e.message),
                      )
                      .then(reload)
                  }
                >
                  Remove
                </Button>
              )}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

/** The tick before publishing something that was not started from what is live now. */
export function StaleTick({ what, checked, onChange }: { what: "draft" | "proposal"; checked: boolean; onChange: (v: boolean) => void }) {
  return (
    <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
      <input type="checkbox" className="mt-0.5" checked={checked} onChange={(e) => onChange(e.target.checked)} />
      This {what} was not started from what is live now, so publishing it can undo a newer change. I checked every change above.
    </label>
  );
}

/** The sheet that stores a draft as a proposal on every relay. `base`: what the draft was started
 *  from; `stale`: that is not what is live now; `check` reads what is live again (somebody may have
 *  published since); `pending`: `changes` are not compared with it yet; `unread`: why it could not be read. */
export function ProposeSheet({ kind, doc, base, stale, check, pending, unread, changes, onClose, onDone }: { kind: Proposal["kind"]; doc: unknown; base: string; stale?: boolean; check?: () => Promise<void>; pending?: boolean; unread?: string | null; changes: string[]; onClose: () => void; onDone?: () => void }) {
  const [note, setNote] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [results, setResults] = useState<RelayResult[] | null>(null);
  const [reading, setReading] = useState(!!check);
  useEffect(() => void check?.().finally(() => setReading(false)), []);
  const waiting = (useProposals(kind, true).list ?? []).filter((p) => !p.unreadable);
  const checking = reading || !!pending;
  const go = async () => {
    setBusy(true);
    setError(null);
    try {
      setResults(await invoke<RelayResult[]>("proposal_put", { kind, doc, note, base }));
      onDone?.();
    } catch (e: any) {
      setError(e.message);
    } finally {
      setBusy(false);
    }
  };
  return (
    <Modal
      onClose={onClose}
      width={600}
      title={
        <>
          <h2 className="text-headline font-semibold">Propose {kind === "team" ? "team document" : kind} change</h2>
          <p className="mt-1 text-caption text-muted">Stored on the relays unsigned, with your name; nothing changes for devices or staff until a key holder reviews, signs and publishes it.</p>
        </>
      }
      footer={
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>{results ? "Done" : "Cancel"}</Button>
          {!results && (
            <Button variant="primary" disabled={busy || checking || !changes.length} onClick={go}>
              {busy ? "Storing…" : checking ? "Checking what is live…" : "Propose"}
            </Button>
          )}
        </div>
      }
    >
      {results ? (
        <RelayResults results={results} ok={() => "proposal stored"} />
      ) : (
        <div className="flex flex-col gap-3">
          <ul className="flex max-h-64 flex-col gap-1 overflow-auto text-caption">
            {changes.length ? changes.map((c, i) => <li key={i}>{c}</li>) : <li>No changes against what is live.</li>}
          </ul>
          {waiting.length > 0 && (
            <p className="text-caption text-warn">
              {waiting.length === 1 ? "Another proposal is" : `${waiting.length} other proposals are`} already waiting, from {waiting.map((p) => `${visible(p.author.name)} (${ago(p.created)})`).join(", ")}. {kind === "release" ? "A key holder publishes them one by one." : "Once a key holder publishes one of them, the others are stale. To add to one, choose “Start from this” beside it."}
            </p>
          )}
          {stale && (
            <p className="text-caption text-warn">
              This draft was not started from what is live now, so it can undo a newer change. The key holder sees it marked as stale. To start from the live {kind === "team" ? "document, reload it on the Team page" : "policy, load the live version under Policy, History"} and make your changes again.
            </p>
          )}
          {unread && !checking && <p className="select-text text-caption text-warn">Could not check everything that is live now ({unread}): this draft may undo a newer change.</p>}
          <Label text="Note for the key holder" hint="Why, ticket number. At most 500 characters.">
            <TextArea rows={3} maxLength={500} value={note} onChange={(e) => setNote(e.target.value)} />
          </Label>
          <ErrorText error={error} />
        </div>
      )}
    </Modal>
  );
}
