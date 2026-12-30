// Team: who may connect to which computer (lib/access.ts): areas, strictness, what the computers
// report, and removing a technician from the team and the access list in one step.
import { useEffect, useId, useState, type ReactNode } from "react";
import { Plus, Trash2 } from "lucide-react";
import { useApp } from "../App";
import { ago, host, invoke, SERVICE, SIGN_ON_PC, visible, type Device, type RelayResult } from "../lib/ipc";
import { alike, alsoPublished, area, areaText, draftOf, ENFORCES, enforces, KIND_TEXT, keysForAll, MODES, MODE_TEXT, passwordsLeft, patternProblem, reported, toPublish, type AccessDraft, type AccessLoaded, type AccessRight, type AccessRule, type Mode } from "../lib/access";
import type { DocMember } from "../lib/teamdoc";
import { PublishSheet } from "./publish";
import { Badge, Button, Card, ErrorText, IconButton, Label, Modal, Segmented, Select, Sub, Table, TextField } from "./ui";

const computers = (n: number) => `${n} computer${n === 1 ? "" : "s"}`;
const KEY_USE_DAYS = 90;

/** Tether IDs behind a line that names their number. */
export function DeviceIds({ devices }: { devices: Device[] }) {
  if (!devices.length) return null;
  return (
    <details className="mt-1">
      <summary className="cursor-pointer text-accent">Show {computers(devices.length)}</summary>
      <ul className="mt-1 max-h-48 select-text overflow-y-auto font-mono text-footnote text-muted" tabIndex={0} aria-label="Computers">
        {devices.map((d) => (
          <li key={d.uuid}>
            {(d.ids ?? [d.id]).join(" or ") || "no ID"}
            {d.ids && <span className="text-warn"> (relays know different keys for it: any of this may be made up)</span>} · {d.version} · {d.os} · {ago(Math.max(d.last_seen, d.access?.last_seen ?? 0))}
          </li>
        ))}
      </ul>
    </details>
  );
}

/** Relays whose computers are not in the list beside it. */
function Missing({ failed }: { failed: string[] }) {
  return failed.map((f) => <ErrorText key={f} error={`Computers of one relay are missing here, and without it a made-up report may count: ${f}`} />);
}

/** Which computers one person may connect to, and whether they may open a terminal there. `right` undefined: not listed. */
function EditArea({ name, right, onSave, onClose }: { name: string; right?: AccessRight; onSave: (r?: AccessRight) => void; onClose: () => void }) {
  const scope = right?.scope;
  const bundle = useApp().live?.bundle ?? null;
  const groups = Object.keys(bundle?.groups ?? {});
  const [kind, setKind] = useState<"none" | "all" | "some">(!scope ? "none" : scope.includes("*") ? "all" : "some");
  const [some, setSome] = useState((scope ?? []).filter((p) => p !== "*"));
  const [terminal, setTerminal] = useState(!!right?.terminal);
  const [text, setText] = useState("");
  const pattern = text.trim();
  const now = area(some, bundle);
  // Taken over from the list, or typed before the group with this name was made.
  const bad = some.map((p) => patternProblem(p, groups)).find(Boolean) ?? null;
  const count = (g: string) => area([g], { groups: {}, assignments: bundle?.assignments ?? {} }).computers;
  const set = (p: string, on: boolean) => setSome((s) => (on ? [...s.filter((x) => x !== p), p] : s.filter((x) => x !== p)));
  return (
    <Modal
      onClose={onClose}
      width={560}
      title={<h2 className="text-headline font-semibold">{name} may connect to</h2>}
      footer={
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={kind === "some" && (!some.length || !!bad || !!pattern)} onClick={() => onSave(kind === "none" ? undefined : { scope: kind === "all" ? ["*"] : some, terminal })}>
            Use this
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-4 text-caption">
        <Segmented
          label="May connect to"
          value={kind}
          onChange={setKind}
          options={[
            { value: "none", label: "No computer" },
            { value: "some", label: "Chosen groups" },
            { value: "all", label: "Everything" },
          ]}
        />
        {kind === "none" && <p className="text-muted">The key is not on the access list. Computers treat it like a stranger's.</p>}
        {kind === "all" && <p className="text-muted">Every computer, also those without a group. The password or Accept is still needed.</p>}
        {kind === "some" && (
          <>
            {!bundle && <p className="text-warn">The live policy, which says what groups there are, could not be read or there is none yet.</p>}
            {groups.length > 0 && (
              <fieldset>
                <legend className="mb-1 font-semibold">Groups of the live policy</legend>
                <div className="flex max-h-56 flex-col gap-1 overflow-y-auto">
                  {groups.map((g) => (
                    <label key={g} className="flex items-center gap-2">
                      <input type="checkbox" checked={some.includes(g)} onChange={(e) => set(g, e.target.checked)} />
                      <span className="min-w-0 break-words">{visible(g)}</span>
                      <span className="text-muted">{computers(count(g))}</span>
                    </label>
                  ))}
                </div>
              </fieldset>
            )}
            <Label text="Every group whose name begins with">
              <div className="flex gap-2">
                <TextField
                  aria-label="Every group whose name begins with"
                  placeholder="acme*"
                  value={text}
                  onChange={(e) => setText(e.target.value)}
                />
                <Button disabled={!pattern || !!patternProblem(star(pattern), groups) || pattern === "*"} onClick={() => (set(star(pattern), true), setText(""))}>
                  Add
                </Button>
              </div>
            </Label>
            <ErrorText error={(pattern && patternProblem(star(pattern), groups)) || bad} />
            {some.some((p) => !groups.includes(p)) && (
              <ul className="flex flex-col gap-1" aria-label="Added names">
                {some.filter((p) => !groups.includes(p)).map((p) => (
                  <li key={p} className="flex items-center gap-2">
                    <span className="font-mono">{visible(p)}</span>
                    <IconButton label={`Remove ${visible(p)}`} onClick={() => set(p, false)}>
                      <Trash2 size={14} />
                    </IconButton>
                  </li>
                ))}
              </ul>
            )}
            <p role="status">
              Covers now: {now.groups.length ? `${now.groups.map((g) => `${visible(g.name)} (${g.computers})`).join(", ")}; together ${computers(now.computers)}.` : "no group."} Computers without a group are not in it.
            </p>
          </>
        )}
        {kind !== "none" && (
          <label className="flex items-start gap-2">
            <input type="checkbox" className="mt-0.5" checked={terminal} onChange={(e) => setTerminal(e.target.checked)} />
            Terminal: may open a command line on these computers, where the policy allows it
          </label>
        )}
      </div>
    </Modal>
  );
}
const star = (p: string) => (p.endsWith("*") ? p : `${p}*`);

/** The rules of one kind of computer; the last row is for every computer no other row fits. */
function Strictness({ profile, rules, onChange }: { profile: string; rules: AccessRule[]; onChange: (r: AccessRule[]) => void }) {
  const bundle = useApp().live?.bundle;
  const [text, setText] = useState("");
  const list = useId();
  const all = Object.entries(bundle?.groups ?? {});
  const groups = all.filter(([, g]) => g.profile === profile).map(([n]) => n);
  const own = rules.filter((r) => !r.groups.includes("*"));
  const rest = rules.find((r) => r.groups.includes("*")) ?? { profile, groups: ["*"], mode: "off" as Mode };
  const save = (special: AccessRule[], others = rest) => onChange([...special, others]);
  const group = text.trim();
  const problem = group ? (own.some((r) => r.groups.includes(group)) ? "There is a line for it already." : patternProblem(group, all.map(([n]) => n))) : null;
  const pick = (label: string, r: AccessRule, set: (m: Mode) => void) => (
    <Select className="max-w-72" aria-label={`${KIND_TEXT[profile]}, ${label}: who gets in`} value={r.mode} onChange={(e) => set(e.target.value as Mode)}>
      {MODES.map((m) => (
        <option key={m} value={m}>
          {MODE_TEXT[m]}
        </option>
      ))}
    </Select>
  );
  return (
    <div role="group" aria-label={`Computers with ${KIND_TEXT[profile]}`}>
      <h4 className="mb-2 text-caption font-semibold">Computers with {KIND_TEXT[profile]}</h4>
      <ul className="flex flex-col gap-2 text-caption">
        {own.map((r, i) => {
          const name = r.groups.map(visible).join(", ");
          return (
            <li key={r.groups.join("\n")} className="flex flex-wrap items-center gap-2">
              <span className="min-w-0 flex-1 break-words">Group {name}</span>
              {pick(`group ${name}`, r, (mode) => save(own.map((x, j) => (j === i ? { ...x, mode } : x))))}
              <IconButton label={`Remove the line for group ${name} (${KIND_TEXT[profile]})`} onClick={() => save(own.filter((_, j) => j !== i))}>
                <Trash2 size={16} />
              </IconButton>
            </li>
          );
        })}
        <li className="flex flex-wrap items-center gap-2">
          <span className="min-w-0 flex-1">{own.length ? "All others, also without a group" : "All, also without a group"}</span>
          {pick("all others", rest, (mode) => save(own, { ...rest, mode }))}
          {own.length > 0 && <span className="w-9" aria-hidden />}
        </li>
      </ul>
      <div className="mt-2 flex gap-2">
        <TextField className="max-w-72" aria-label={`Group of ${KIND_TEXT[profile]} computers with an own line`} placeholder="Group, or servers*" list={list} value={text} onChange={(e) => setText(e.target.value)} />
        <datalist id={list}>
          {groups.map((g) => (
            <option key={g} value={g} />
          ))}
        </datalist>
        <Button size="sm" className="h-9" disabled={!group || !!problem} onClick={() => (save([...own, { profile, groups: [group], mode: rest.mode }]), setText(""))}>
          <Plus size={16} /> Own line
        </Button>
      </div>
      <ErrorText error={problem} />
    </div>
  );
}

/** The card on the Team page. `draft` null: there is no list and nobody has started one. */
export function AccessCard({
  loaded,
  draft,
  members,
  fp,
  devices,
  missing,
  onChange,
  error,
  problem,
  size,
}: {
  loaded: AccessLoaded | null;
  draft: AccessDraft | null;
  members: DocMember[];
  fp: (key: string) => string;
  /** null: not read. */
  devices: Device[] | null;
  /** Relays whose devices could not be read. */
  missing: string[];
  onChange: (d: AccessDraft) => void;
  error: string | null;
  problem: string | null;
  /** The signed list and what a technician's app can hand over (access_check). */
  size: { size: number; attached: number } | null;
}) {
  const { can, live, state } = useApp();
  const sign = can("sign") && !SERVICE;
  const [editing, setEditing] = useState<DocMember | null>(null);
  const [use, setUse] = useState<{ used: Record<string, number | null>; failed: string[] } | null>(null);
  const staff = draft?.staff ?? {};
  const all = members.filter((m) => staff[m.key]?.scope.includes("*"));
  const ask = sign && loaded?.list ? all.map((m) => m.key).join() : "";
  useEffect(() => {
    let current = true;
    setUse(null);
    if (ask) invoke<NonNullable<typeof use>>("access_key_use", { keys: ask.split(",") }).then((u) => current && setUse(u), (e) => current && setUse({ used: {}, failed: [e.message] }));
    return () => void (current = false);
  }, [ask]);

  const head = <h2 className="text-headline font-semibold">Who may connect to which computer</h2>;
  if (error || !loaded)
    return (
      <Card>
        {head}
        {error ? <ErrorText error={`The access list could not be read: ${error}`} /> : <p className="mt-1 text-caption text-muted">Reading the access list from the relays…</p>}
      </Card>
    );
  const reads = loaded.failed.map((f) => <ErrorText key={f} error={f} />);
  if (!draft)
    return (
      <Card>
        {head}
        <p className="mt-1 text-caption text-muted">
          There is no access list, so everybody who knows a computer's password, or whom its user accepts, gets in. An access list names your technicians and their computers. Computers from version {ENFORCES} check it themselves, whatever the relays do.
        </p>
        {reads}
        {sign ? (
          <Button size="sm" className="mt-3" disabled={!loaded.reviewed.length && loaded.failed.length > 0} onClick={() => onChange({ org: "", rules: [], staff: {} })}>
            Set up an access list
          </Button>
        ) : (
          <p className="mt-2 text-caption text-muted">{SERVICE && can("sign") ? SIGN_ON_PC : "A key holder can set one up."}</p>
        )}
      </Card>
    );

  const list = loaded.list;
  const report = devices && list && reported(devices, list.serial);
  const rows = members.filter((m) => staff[m.key] || (!m.service && !m.manage?.length));
  const unknown = list?.staff.filter((s) => !s.key) ?? [];
  const unused = use && !use.failed.length ? all.filter((m) => (use.used[m.key] ?? 0) < Date.now() / 1000 - KEY_USE_DAYS * 86_400) : [];
  const relays = state.servers.length;
  const set = (d: Partial<AccessDraft>) => onChange({ ...draft, ...d });
  const rulesOf = (p: string) => draft.rules.filter((r) => r.profile === p);
  return (
    <Card>
      {head}
      <p className="mt-1 text-caption text-muted">
        Computers from version {ENFORCES} check this list themselves. It comes on top of the password or Accept, it never replaces them. A change reaches a computer at its next policy check, normally within 15 minutes.
      </p>
      <div className="mt-3 flex flex-col gap-1 text-caption">
        {list ? (
          <p>
            Access list serial {list.serial}, live on {relays - loaded.differ.length - loaded.failed.length} of {relays} relay{relays === 1 ? "" : "s"}.
          </p>
        ) : (
          <p>Not published yet. Start with “{MODE_TEXT.off}”: the Accept card then shows who is verified, and nobody is refused.</p>
        )}
        {report && (
          <div>
            <p>
              Reported by {report.done} of {computers(report.of)}, as the relays pass it on.
              {report.behind > 0 && ` ${report.behind} have an older list or none, or sent no signed report yet.`}
              {report.old.length > 0 && ` ${report.old.length} run a version before ${ENFORCES} and check nothing.`}
            </p>
            <DeviceIds devices={report.old} />
            <Missing failed={missing} />
          </div>
        )}
        {report && report.ahead.length > 0 && (
          <div className="text-warn" role="alert">
            <p>
              {computers(report.ahead.length)} {report.ahead.length === 1 ? "reports" : "report"} access list serial {Math.max(...report.ahead.map((d) => d.access!.serial))}, newer than the relays serve. The report may be made up: whoever reaches a relay can send one. If you know a computer below, a relay may have been restored from a backup, or another key holder's publish got lost: then publish from the PC that published last, because computers ignore a list with a lower serial.
            </p>
            <DeviceIds devices={report.ahead} />
          </div>
        )}
        {loaded.rolled_back && <p className="select-text text-warn">{loaded.rolled_back}</p>}
        {loaded.previous_key && <p className="text-warn">This list was signed with a previous admin key. Check every entry, then sign and publish it with the present key.</p>}
        {loaded.newer && <p className="text-warn">{loaded.newer}</p>}
        {!loaded.rolled_back && loaded.differ.map((s) => (
          <p key={s} className="text-warn">
            {host(s)} serves another access list, or none. Publish to bring every relay to the one below.
          </p>
        ))}
        {reads}
        {!sign && <p className="text-muted">{SERVICE && can("sign") ? SIGN_ON_PC : "Shown only: changing it needs a key holder."}</p>}
      </div>
      <fieldset disabled={!sign} className="mt-4 flex flex-col gap-6">
        <Label text="Organisation" hint="Shown on the Accept card after the technician's name. Everybody can read it, and the names of the groups below.">
          <TextField className="max-w-96" maxLength={64} value={draft.org} onChange={(e) => set({ org: e.target.value })} placeholder="Example IT" />
        </Label>
        <div>
          <h3 className="mb-2 text-callout font-semibold">Technicians</h3>
          <Table head={["Name", "May connect to", ...(sign ? ["Last used at a relay", ""] : [])]} empty={!rows.length && !unknown.length && "No key entries. Add technicians under Key entries."}>
            {rows.map((m) => {
              const { scope, terminal } = staff[m.key] ?? {};
              const a = area(scope ?? [], live?.bundle ?? null);
              return (
                <tr key={m.key}>
                  <td>
                    <span className="font-semibold">{visible(m.name)}</span>
                    <Sub mono>{fp(m.key)}</Sub>
                  </td>
                  <td>
                    <span className={`break-words ${scope ? "" : "text-muted"}`}>{visible(areaText(scope))}</span>
                    {scope && !scope.includes("*") && live?.bundle && (
                      <Sub>
                        {a.groups.length ? `${a.groups.map((g) => visible(g.name)).join(", ")} · ${computers(a.computers)}` : "no group"}
                        {a.empty.length > 0 && <span className="text-warn"> · no computer in {visible(a.empty.join(", "))}</span>}
                      </Sub>
                    )}
                    {terminal && <Sub>Terminal, where the policy allows it</Sub>}
                  </td>
                  {sign && (
                    <>
                      <td className="text-muted">{!scope?.includes("*") ? "" : !list || !use ? "…" : use.used[m.key] ? ago(use.used[m.key]) : use.failed.length ? "not known" : `not in ${KEY_USE_DAYS} days`}</td>
                      <td className="text-right">
                        <Button size="sm" aria-label={`Change what ${m.name} may connect to`} onClick={() => setEditing(m)}>
                          Change…
                        </Button>
                      </td>
                    </>
                  )}
                </tr>
              );
            })}
            {unknown.map((s) => (
              <tr key={s.k}>
                <td>
                  <span className="text-warn">Unknown key</span>
                  <Sub mono>{s.k}</Sub>
                </td>
                <td colSpan={sign ? 3 : 1}>
                  {visible(areaText(s.scope))}
                  {s.terminal && <Sub>Terminal, where the policy allows it</Sub>}
                  <Sub>No key entry of the team has it. It is dropped at the next publish.</Sub>
                </td>
              </tr>
            ))}
          </Table>
          {unused.length > 0 && (
            <p className="mt-2 text-caption text-warn" role="alert">
              {unused.map((m) => visible(m.name)).join(", ")}: no use at a relay seen for {KEY_USE_DAYS} days. Is one of them your spare key? Start Tether on its PC, open Team there and check that it still works. Somebody who signs in with the organisation's account does not use the key at a relay, so nothing is seen of it either.
            </p>
          )}
          {use?.failed.map((f) => <ErrorText key={f} error={`When the keys were last used is not known: ${f}`} />)}
          {size && size.size > size.attached && (
            <p className="mt-2 text-caption text-warn">
              The signed list is {Math.ceil(size.size / 1024)} KiB. Above {size.attached >> 10} KiB technicians' apps no longer hand it to computers that are behind: those get it from the relays only.
            </p>
          )}
        </div>
        <div>
          <h3 className="text-callout font-semibold">Who gets in</h3>
          <p className="mb-3 mt-1 text-caption text-muted">
            “{MODE_TEXT.accept}”: without a listed key the right password is not enough, somebody at the computer has to click Accept. “{MODE_TEXT.required}”: everybody else is refused; for computers without a user. The first line that fits a computer counts.
          </p>
          <div className="flex flex-col gap-5">
            {["technician", "customer"].map((p) => (
              <Strictness key={p} profile={p} rules={rulesOf(p)} onChange={(r) => set({ rules: [...["technician", "customer"].flatMap((x) => (x === p ? r : rulesOf(x))), ...draft.rules.filter((x) => !(x.profile in KIND_TEXT))] })} />
            ))}
          </div>
        </div>
        <ErrorText error={problem} />
      </fieldset>
      {editing && (
        <EditArea
          name={visible(editing.name)}
          right={staff[editing.key]}
          onClose={() => setEditing(null)}
          onSave={(r) => {
            const { [editing.key]: _, ...others } = staff;
            set({ staff: r ? { ...others, [editing.key]: r } : others });
            setEditing(null);
          }}
        />
      )}
    </Card>
  );
}

/** Whether the organisation can lock itself out, for the list as it is published. */
export function FewKeys({ left, children }: { left: number | null; children?: ReactNode }) {
  if (left === null || left > 1) return null;
  return (
    <div className="mt-3 text-caption text-warn" data-testid="few-keys">
      <p>
        <Badge tone="warn">warning</Badge> After this, {left ? "only one key" : "no key"} may connect to everything, while some computers accept only listed staff. {left ? "Add another one soon: if it is lost, nobody gets in." : "Nobody gets into those that are in nobody's area."}
      </p>
      {children}
    </div>
  );
}

/** What a stricter list means, before it is signed. `raised`: the strictest mode it newly asks for. */
export function StricterReview({ raised, draft, members, devices, missing, checked, onChange }: { raised: Mode; draft: AccessDraft; members: DocMember[]; devices: Device[] | null; missing: string[]; checked: boolean; onChange: (v: boolean) => void }) {
  const bundle = useApp().live?.bundle ?? null;
  if (raised === "off") return null;
  const old = devices?.filter((d) => !enforces(d)) ?? [];
  const empty = members.flatMap((m) => area(draft.staff[m.key]?.scope ?? [], bundle).empty.map((p) => `${visible(p)} (${visible(m.name)})`));
  return (
    <div className="mt-3 rounded-xl border border-warn/60 p-3 text-caption" data-testid="stricter">
      <p className="text-warn">Some computers get stricter. When this reaches them, running sessions that no longer meet it end.</p>
      {raised === "required" && (
        <>
          <ul className="mt-2 list-disc pl-5">
            <li>
              {devices ? `${old.length} of ${computers(devices.length)} run a version before ${ENFORCES}: they check nothing and still let everybody in who knows the password.` : "The device list could not be read: computers with an older version still let everybody in who knows the password."}
              <DeviceIds devices={old} />
              <Missing failed={missing} />
            </li>
            <li>{!bundle ? "The live policy could not be read, so areas without a computer are not known." : empty.length ? `Areas without a computer, maybe mistyped: ${empty.join(", ")}.` : "Every area has a computer."}</li>
            <li>Technicians whose app is older than {ENFORCES} cannot prove who they are and are refused.</li>
          </ul>
          <label className="mt-2 flex items-start gap-2 font-semibold text-warn">
            <input type="checkbox" className="mt-0.5" checked={checked} onChange={(e) => onChange(e.target.checked)} />
            I checked these points, and Sessions for people who still connect without being listed.
          </label>
        </>
      )}
    </div>
  );
}

/** One step: the chosen entries leave the team document and the access list, both are published. */
export function RemoveTechnician({
  member,
  members,
  list,
  fp,
  devices,
  missing,
  run,
  draftOnly,
  onClose,
}: {
  member: DocMember;
  members: DocMember[];
  list: AccessLoaded["list"];
  fp: (key: string) => string;
  devices: Device[] | null;
  missing: string[];
  /** `nobody`: confirmed that no key for everything is left. */
  run: (keys: string[], skip: string[], nobody: boolean) => Promise<RelayResult[]>;
  /** Takes the entry out of the draft only, for example to add the person's new key. */
  draftOnly: () => void;
  onClose: () => void;
}) {
  const others = alike(member, members);
  const [keys, setKeys] = useState([member.key]);
  const { open, text } = passwordsLeft(devices, missing);
  const left = list && keysForAll(toPublish(draftOf(list), members.filter((m) => !keys.includes(m.key))));
  const also = list ? alsoPublished(list, members, keys, fp) : [];
  // A tick covers only what it was set for.
  const confirm = also.length || left === 0 ? JSON.stringify([left, also]) : "";
  const [ticked, setTicked] = useState("");
  const todo = (
    <div className="mt-4 text-caption">
      <h3 className="mb-1 font-semibold">Still to do by hand</h3>
      <ul className="list-disc pl-5">
        <li>
          Change the passwords this person knew {text}
          <DeviceIds devices={open} />
          <Missing failed={missing} />
          {devices && <Sub>This rests on what the computers report through the relays, which is no proof. A report that is not signed, or for which two relays know different keys, does not count.</Sub>}
        </li>
        <li>If the person signs in with the organisation's account: disable it there, and add its object id to the deny list.</li>
        <li>If the person had a copy of Tether Manage's keys, they can still sign: the admin key has to be replaced.</li>
      </ul>
    </div>
  );
  return (
    <PublishSheet
      title={`Remove ${visible(member.name)}`}
      action="Remove and publish"
      blocked={!keys.length || ticked !== confirm}
      onClose={onClose}
      run={(skip) => run(keys, skip, left === 0)}
      after={() => todo}
      warning={<p className="text-caption text-muted">A relay that does not get this keeps the old entries: publish again when it answers. Other changes on this page are not published with it.</p>}
    >
      <fieldset className="text-caption">
        <legend className="mb-1 font-semibold">Entries to remove</legend>
        {[member, ...others].map((m) => (
          <label key={m.key} className="flex items-center gap-2 py-0.5">
            <input type="checkbox" checked={keys.includes(m.key)} onChange={(e) => setKeys((k) => (e.target.checked ? [...k, m.key] : k.filter((x) => x !== m.key)))} />
            <span className="min-w-0 break-words">{visible(m.name)}</span>
            <code className="font-mono text-footnote text-muted">{fp(m.key)}</code>
          </label>
        ))}
        {others.length > 0 && <p className="mt-1 text-muted">Others with a similar name: the person's other devices, or somebody else. Compare before you tick.</p>}
      </fieldset>
      <p className="mt-3 text-caption">
        {list
          ? `The keys stop working at the relays at once. Computers from version ${ENFORCES} treat them as a stranger's as soon as they have the new access list, normally within 15 minutes, and end a running session that no longer meets their setting.`
          : "The keys stop working at the relays. There is no access list, so this does not change who can connect to a computer: that needs new passwords."}
      </p>
      {also.length > 0 && (
        <div className="mt-3 text-caption text-warn">
          <p>The access list and the team document do not fit together. This is published too:</p>
          <ul className="mt-1 list-disc pl-5">
            {also.map((c) => (
              <li key={c.text} className="break-words">{visible(c.text.replace(/`/g, ""))}</li>
            ))}
          </ul>
          <p className="mt-1">If one of them is a colleague, cancel and add the key entry first.</p>
        </div>
      )}
      <FewKeys left={left} />
      {confirm && (
        <label className="mt-2 flex items-start gap-2 text-caption font-semibold text-warn">
          <input type="checkbox" className="mt-0.5" checked={ticked === confirm} onChange={(e) => setTicked(e.target.checked ? confirm : "")} />
          I read this and want to publish it all the same.
        </label>
      )}
      {todo}
      <p className="mt-3 text-caption text-muted">
        Only a new key for the same person?{" "}
        <button type="button" className="text-accent underline" onClick={draftOnly}>
          Take the entry out of the draft
        </button>{" "}
        and add the new one before you publish.
      </p>
    </PublishSheet>
  );
}
