import { useEffect, useRef, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { Plus, RefreshCw, Trash2 } from "lucide-react";
import { useApp, type Proposal } from "../App";
import { host, inTauri, invoke, SERVICE, SIGN_ON_PC, when, type RelayResult } from "../lib/ipc";
import { fingerprint, keyProblem, nameProblem, parseKey } from "../lib/team";
import { visible } from "../lib/activity";
import { emptyOidc, grantText, hasManageEntries, lockedOut, manageText, sameDoc, standardRoles, teamChanges, withManage, type DocMember, type Grants, type Oidc, type TeamChange, type TeamDoc } from "../lib/teamdoc";
import { isMe, ROLES, ROLE_TEXT, type Role } from "../lib/roles";
import { PublishSheet, useLiveChanged } from "../components/publish";
import { Proposals, ProposeSheet, removeProposal, StaleTick, useProposals } from "../components/proposals";
import { Badge, Button, Card, ErrorText, IconButton, Label, Modal, PageHeader, Select, Table, TextArea, TextField, Toggle } from "../components/ui";

interface Loaded {
  doc: TeamDoc;
  /** The relays serve a signed document (else a plain roster, shown as the first document it becomes). */
  signed: boolean;
  /** The hash of `doc` as the relays serve it. */
  base: string;
  /** Relays whose document is not the newest one. */
  differ: string[];
  /** Those of `differ` that serve the newest live serial: the same as `doc`'s (two key holders
   *  published at once), or a lower one when `rolled_back`. */
  split: { server: string; doc: TeamDoc }[];
  failed: string[];
  /** This PC published a higher serial than any relay serves: `doc` is this PC's copy (team_load). */
  rolled_back?: string | null;
  /** This PC holds a higher serial signed with another admin key, which is not used. */
  ignored?: string | null;
  /** The document was signed with a previous admin key: publish it again with the present one. */
  previous_key?: boolean;
}

/** Fingerprints of the given keys, computed as they appear. */
function useFingerprints(keys: string[]) {
  const [fps, setFps] = useState<Record<string, string>>({});
  useEffect(() => {
    const missing = keys.filter((k) => !(k in fps));
    if (!missing.length) return;
    Promise.all(missing.map(async (k) => [k, parseKey(k) ? await fingerprint(parseKey(k)!) : "invalid key"] as const)).then((pairs) => setFps((f) => ({ ...f, ...Object.fromEntries(pairs) })));
  }, [keys.join(",")]);
  return fps;
}

const patterns = (t: string) => t.split(",").map((s) => s.trim()).filter(Boolean);

/** A change's text with its values (between backticks) in a monospace font. */
const mono = (t: string) => t.split("`").map((s, i) => (i % 2 ? <code key={i} className="select-text font-mono">{s}</code> : s));

/** What a publish changes: security-relevant changes first, as warnings. */
function TeamChangeList({ changes }: { changes: TeamChange[] }) {
  return (
    <ul className="flex flex-col gap-1 text-caption">
      {changes.map((c, i) => (
        <li key={i} className={c.risk ? "rounded-md border border-warn/60 px-2 py-1 text-warn" : ""}>
          {c.risk && <Badge tone="warn">security</Badge>} {mono(visible(c.text))}
        </li>
      ))}
    </ul>
  );
}

const NEEDS_080 = "Before such an entry is published, every relay and every copy of Tether Manage must run 0.8.0 or newer. An older relay refuses the document; an older Tether Manage can no longer open the new one. As long as one relay still has the old document, an older Tether Manage can publish that one again and undo the new one: publish until every relay has it.";

/** The Tether Manage roles of one key entry. */
function ManageRoles({ roles, onChange }: { roles: Role[]; onChange: (r: Role[]) => void }) {
  return (
    <fieldset className="text-caption">
      <legend className="mb-1 font-semibold">Tether Manage roles</legend>
      <div className="flex flex-wrap gap-x-4 gap-y-1">
        {ROLES.map((r) => (
          <label key={r} className="flex items-center gap-2">
            <input type="checkbox" checked={roles.includes(r)} onChange={(e) => onChange(ROLES.filter((x) => (x === r ? e.target.checked : roles.includes(x))))} />
            {ROLE_TEXT[r]}
          </label>
        ))}
      </div>
      <p className="mt-1 text-muted">For a person who uses Tether Manage with this key (a local account). The entry then has no team permission in the desktop app. No role signs or publishes: that needs the keys.</p>
      {roles.length > 0 && <p className="mt-1 text-warn">{NEEDS_080}</p>}
    </fieldset>
  );
}

function EditManageRoles({ member, onSave, onClose }: { member: DocMember; onSave: (r: Role[]) => void; onClose: () => void }) {
  const [roles, setRoles] = useState<Role[]>(member.manage ?? []);
  const emptied = !roles.length && !!member.manage?.length;
  return (
    <Modal
      onClose={onClose}
      width={560}
      title={<h2 className="text-headline font-semibold">{member.name}</h2>}
      footer={
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={emptied} onClick={() => onSave(roles)}>
            Use these roles
          </Button>
        </div>
      }
    >
      <ManageRoles roles={roles} onChange={setRoles} />
      {emptied && <p className="mt-2 text-caption text-warn">Without a role this would be a technician entry, which sees the device list and shared tags and can create invitations. To take the person's access away, cancel and remove the entry.</p>}
      {roles.length > 0 && !member.manage?.length && <p className="mt-2 text-caption text-warn">The entry loses its team permissions and customers.</p>}
    </Modal>
  );
}

function AddMember({ members, onAdd, onClose }: { members: DocMember[]; onAdd: (m: DocMember) => void; onClose: () => void }) {
  const [name, setName] = useState("");
  const [key, setKey] = useState("");
  const [service, setService] = useState(false);
  const [roles, setRoles] = useState<Role[]>([]);
  const [fp, setFp] = useState<string | null>(null);
  const nameErr = name ? nameProblem(name.trim()) : null;
  const keyErr = key.trim() ? keyProblem(key, members) : null;
  useEffect(() => {
    const raw = parseKey(key);
    setFp(null);
    if (raw) fingerprint(raw).then(setFp);
  }, [key]);
  const ok = name.trim() && !nameErr && key.trim() && !keyErr;
  return (
    <Modal
      onClose={onClose}
      width={560}
      title={
        <>
          <h2 className="text-headline font-semibold">Add a key entry</h2>
          <p className="mt-1 text-caption text-muted">A service (the bridge, a script), a break-glass technician who works with a key instead of signing in, or a person's local account for Tether Manage. The app shows its public key and fingerprint under Team; compare the fingerprint.</p>
        </>
      }
      footer={
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>Cancel</Button>
          <Button variant="primary" disabled={!ok} onClick={() => onAdd(withManage({ name: name.trim(), key: key.replace(/\s+/g, ""), write: false, audit: false, sbom: true, agent: false, customers: ["*"], service }, roles))}>
            Add
          </Button>
        </div>
      }
    >
      <div className="flex flex-col gap-4">
        <Label text="Name" hint="1–64 characters.">
          <TextField data-autofocus maxLength={64} value={name} onChange={(e) => setName(e.target.value)} placeholder="Monitoring bridge" />
        </Label>
        <ErrorText error={nameErr} />
        <Label text="Public key" hint="44 characters, ends with =.">
          <TextArea rows={2} className="font-mono" value={key} onChange={(e) => setKey(e.target.value)} />
        </Label>
        <ErrorText error={keyErr} />
        {fp && !keyErr && (
          <p className="text-caption">
            Fingerprint <code className="select-text font-mono font-semibold">{fp}</code>
          </p>
        )}
        <label className="flex items-center gap-3 text-caption">
          <Toggle label="Service entry (keeps working with sign-in only)" checked={service} onChange={setService} />
          Service entry (keeps working with sign-in only)
        </label>
        <ManageRoles roles={roles} onChange={setRoles} />
      </div>
    </Modal>
  );
}

const OIDC_FIELDS: [keyof Oidc, string, string][] = [
  ["issuer", "Issuer", "Entra ID: https://login.microsoftonline.com/<tenant id>/v2.0 (v2 tokens: set requestedAccessTokenVersion to 2 in the Tether API registration's manifest)."],
  ["tenant", "Tenant (directory) id", "The tid every token must carry."],
  ["audience", "Audience: the Tether API registration's client id", "A v2 token's aud is always the API's client id, not its App ID URI."],
  ["client_id", "Client id of the Tether desktop app registration", "A public client with the redirect URI http://localhost (any port); Tether Manage signs in with it too."],
  ["scope", "Scope", "The API's scope, e.g. api://<API client id>/access; openid and offline_access are added."],
];

function RoleRow({ name, g, set, remove }: { name: string; g: Grants; set: (g: Grants) => void; remove: () => void }) {
  const flag = (k: "write" | "audit" | "sbom" | "agent") => <Toggle label={`${name}: ${k}`} checked={!!g[k]} disabled={!!g.manage} onChange={(v) => set({ ...g, [k]: v })} />;
  return (
    <tr>
      <td className="select-text font-mono text-footnote">{name}</td>
      <td>
        <Select aria-label={`${name}: Tether Manage role`} value={g.manage ?? ""} onChange={(e) => set(e.target.value ? { manage: e.target.value as Role } : {})}>
          <option value="">Team (desktop)</option>
          {ROLES.map((r) => (
            <option key={r} value={r}>
              Tether Manage: {ROLE_TEXT[r]}
            </option>
          ))}
        </Select>
      </td>
      <td>{flag("write")}</td>
      <td>{flag("audit")}</td>
      <td>{flag("sbom")}</td>
      <td>{flag("agent")}</td>
      <td>
        <TextField aria-label={`${name}: customers`} disabled={!!g.manage} value={(g.customers ?? []).join(", ")} placeholder="every customer" onChange={(e) => set({ ...g, customers: patterns(e.target.value) })} />
      </td>
      <td className="text-right">
        <IconButton label={`Remove role ${name}`} onClick={remove}>
          <Trash2 size={16} />
        </IconButton>
      </td>
    </tr>
  );
}

export function Team() {
  const { state, can, toast } = useApp();
  const [loaded, setLoaded] = useState<Loaded | null>(null);
  // In the app's state: unpublished changes are still here after a visit to another page.
  const { teamDraft, setTeamDraft, teamEdited } = useApp();
  const draft = teamDraft?.doc ?? null;
  const [error, setError] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [adding, setAdding] = useState(false);
  const [rolesOf, setRolesOf] = useState<number | null>(null);
  const [newRole, setNewRole] = useState("");
  const [newDeny, setNewDeny] = useState("");
  const [sheet, setSheet] = useState<"publish" | "propose" | null>(null);
  const [reviewing, setReviewing] = useState<Proposal | null>(null);
  const proposals = useProposals("team", can("read-proposals-policy"));
  const fps = useFingerprints([loaded?.doc, ...(loaded?.split.map((s) => s.doc) ?? []), draft].flatMap((d) => d?.members.map((m) => m.key) ?? []));
  const fp = (key: string) => fps[key] ?? "…";

  const load = (discard = false) => {
    setError(null);
    return invoke<Loaded>("team_load").then(
      (l) => {
        setLoaded(l);
        // A draft without changes follows the relays: another publish must not show as undone by it.
        setTeamDraft((d) => (discard || !d || (loaded && sameDoc(loaded.doc, d.doc)) || sameDoc(l.doc, d.doc) ? { doc: l.doc, base: l.base } : d));
      },
      (e) => setError(e.message),
    );
  };
  // Another server list: the kept draft belongs to the old one.
  const server = useRef(state.settings.server);
  useEffect(() => {
    load(server.current !== state.settings.server);
    server.current = state.settings.server;
  }, [state.settings.server]);
  // The relay's checks of the draft (tether_trust's TeamDoc::validate).
  useEffect(() => {
    if (draft) invoke("team_check", { doc: draft }).then(() => setProblem(null), (e) => setProblem(e.message));
  }, [draft]);

  const dirty = !!(loaded && draft && (!sameDoc(loaded.doc, draft) || !loaded.signed || loaded.rolled_back || loaded.previous_key));
  const changed = useRef(false);
  changed.current = !!draft && (!loaded || dirty);
  useEffect(() => () => void (changed.current || setTeamDraft(null)), []);
  // Until the relays' document is there to compare, a draft kept from an earlier visit counts as changed.
  teamEdited.current = !!draft && (!loaded || !sameDoc(loaded.doc, draft)) && !(teamDraft?.proposed && sameDoc(teamDraft.proposed, draft));
  // Its proposal is gone from the relays: the draft is only here again.
  useEffect(() => {
    const waiting = proposals.list;
    if (waiting) setTeamDraft((d) => (d?.proposed && !waiting.some((p) => !p.unreadable && sameDoc(p.doc, d.proposed!)) ? { ...d, proposed: undefined } : d));
  }, [proposals.list]);
  const reloadAll = async () => {
    if (dirty && inTauri && !(await ask("Load the team document from the relays? Your unpublished changes are discarded.", { title: "Reload", kind: "warning" }))) return;
    setReviewing(null);
    load(true);
  };
  const edit = (f: (d: TeamDoc) => TeamDoc) => setTeamDraft((t) => t && { ...t, doc: f(t.doc) });
  const setMember = (i: number, m: Partial<DocMember>) => edit((d) => ({ ...d, members: d.members.map((x, j) => (j === i ? { ...x, ...m } : x)) }));
  // From a plain roster: everything in the first signed document is new to review.
  const changes: TeamChange[] = loaded && draft ? [...(!loaded.signed ? [{ text: "First signed team document: the relays then refuse plain rosters", risk: true, confirm: false }] : []), ...(loaded.rolled_back ? [{ text: "This PC's last published team document goes back to the relays, which serve an older one", risk: true, confirm: false }] : []), ...(loaded.previous_key ? [{ text: "Signed with a previous admin key until now: every entry is listed, as anyone who has that key could have changed them", risk: true, confirm: true }] : []), ...teamChanges(loaded.signed && !loaded.previous_key ? loaded.doc : null, draft, fp)] : [];
  const split = draft ? (loaded?.split ?? []).map((s) => ({ server: s.server, serial: s.doc.serial, changes: teamChanges(s.doc, draft, fp) })) : [];
  const older = loaded?.differ.filter((s) => !split.some((x) => x.server === s)) ?? [];
  const all = [...changes, ...split.flatMap((s) => s.changes)];
  const mustTick = all.some((c) => c.confirm);
  const mustCompare = all.some((c) => c.newKey);
  const reviewed = loaded ? [loaded.doc, ...loaded.split.map((s) => s.doc)] : [];
  const { notice, accept } = useLiveChanged("team document", (loaded?.rolled_back ? loaded.split[0]?.doc : loaded?.doc)?.serial, JSON.stringify(reviewed));
  const [ticked, setTicked] = useState(false);
  const [compared, setCompared] = useState(false);
  // Publishing it can undo a newer change.
  const stale = !!(loaded && teamDraft && changes.length && loaded.base !== teamDraft.base);
  const [staleOk, setStaleOk] = useState(false);
  // The first entry with Tether Manage roles: older versions refuse the whole document.
  const needs080 = !!(loaded && draft && hasManageEntries(draft) && !hasManageEntries(loaded.doc));
  const [ok080, setOk080] = useState(false);
  // A tick covers only the changes it was set for.
  useEffect(() => (setTicked(false), setCompared(false), setStaleOk(false), setOk080(false)), [loaded]);
  const out = draft ? lockedOut(draft) : [];
  const editable = can("sign") || can("propose-team");

  return (
    <>
      <PageHeader title="Team" sub="The signed team document: staff sign-in, what each directory role may do, the deny list, and key entries for services and break-glass.">
        <IconButton label="Reload from the relays" onClick={reloadAll}>
          <RefreshCw size={16} />
        </IconButton>
        {can("sign") ? (
          <Button variant="primary" disabled={(!dirty && !loaded?.differ.length) || !!problem} onClick={() => (accept(), setSheet("publish"), load())} title={problem ?? undefined}>
            Sign and publish…
          </Button>
        ) : can("propose-team") ? (
          <Button variant="primary" disabled={!dirty || !!problem} onClick={() => setSheet("propose")} title={problem ?? "Stored for a key holder to sign and publish"}>
            Propose…
          </Button>
        ) : (
          SERVICE && <span className="text-caption text-muted">{SIGN_ON_PC}</span>
        )}
      </PageHeader>
      <ErrorText error={error} />
      <Proposals
        kind="team"
        list={proposals.list}
        error={proposals.error}
        reload={proposals.load}
        review={
          can("sign")
            ? (p) => {
                setTeamDraft({ doc: p.doc as TeamDoc, base: p.base });
                setReviewing(p);
                toast(`Loaded the proposal of ${p.author.name}: its changes against the live document are listed when you publish.`);
              }
            : undefined
        }
        start={(p) => setTeamDraft({ doc: p.doc as TeamDoc, base: p.base })}
        dirty={teamEdited.current}
      />
      {reviewing && (
        <p className="mb-4 text-caption" role="status">
          <Badge tone="ink">Reviewing</Badge> the proposal of {reviewing.author.name} ({when(reviewing.created)})
          {reviewing.stale.length > 0 && <span className="text-warn"> · it was not started from what is live now</span>}
          {isMe(state.signin, reviewing.author) && <span className="text-warn"> · you proposed it yourself</span>}
        </p>
      )}
      {loaded && !loaded.signed && (
        <p className="mb-3 text-caption text-warn">The relays still use a plain roster. Below is the first team document it becomes (every entry keeps today's rights); signing and publishing it switches the relays to signed documents for good.</p>
      )}
      {loaded?.rolled_back && <p className="mb-3 select-text text-caption text-warn">{loaded.rolled_back}</p>}
      {loaded?.previous_key && <p className="mb-3 text-caption text-warn">This document was signed with a previous admin key. Check every entry, then sign and publish it with the present key.</p>}
      {loaded?.ignored && <p className="mb-3 select-text text-caption text-warn">{loaded.ignored}</p>}
      {older.map((s) => (
        <p key={s} className="text-caption text-warn">
          {host(s)} serves an older team document. Publish to bring every relay to the one below.
        </p>
      ))}
      {!loaded?.rolled_back && split.map((s) => (
        <p key={s.server} className="text-caption text-warn">
          {host(s.server)} serves another team document with the same serial (two key holders published at the same time). Review and publish to bring every relay to one.
        </p>
      ))}
      {loaded?.failed.map((f) => (
        <p key={f} className="select-text text-caption text-danger">
          {f}
        </p>
      ))}
      <ErrorText error={problem} />
      {draft && (
        <fieldset disabled={!editable} className="flex flex-col gap-6">
          <Card>
            <div className="flex items-center justify-between">
              <h2 className="text-headline font-semibold">Staff sign-in</h2>
              <Toggle label="Staff sign in with an identity provider" checked={!!draft.oidc} onChange={(v) => edit((d) => ({ ...d, oidc: v ? (d.oidc ?? emptyOidc()) : null, oidc_only: v && d.oidc_only }))} />
            </div>
            {draft.oidc && (
              <div className="mt-4 grid grid-cols-2 gap-4">
                {OIDC_FIELDS.map(([k, label, hint]) => (
                  <Label key={k} text={label} hint={hint}>
                    <TextField value={draft.oidc![k]} onChange={(e) => edit((d) => ({ ...d, oidc: { ...d.oidc!, [k]: e.target.value.trim() } }))} />
                  </Label>
                ))}
              </div>
            )}
            {draft.oidc && (
              <div className="mt-4">
                <Toggle label="Sign-in only: keys work only for service entries" checked={draft.oidc_only} onChange={(v) => edit((d) => ({ ...d, oidc_only: v }))} />
                {draft.oidc_only && out.length > 0 && (
                  <p className="mt-2 text-caption text-warn" role="alert">
                    Every key entry that is not a service loses team access on every relay that gets this document: {out.join(", ")}. They must sign in instead. Keep at least one break-glass way in (a key holder's keys).
                  </p>
                )}
              </div>
            )}
          </Card>
          <Card>
            <div className="flex items-center justify-between">
              <h2 className="text-headline font-semibold">Directory roles</h2>
              <Button size="sm" onClick={() => edit((d) => ({ ...d, roles: { ...standardRoles(), ...d.roles } }))}>
                Add the standard roles
              </Button>
            </div>
            <p className="mt-1 text-caption text-muted">App role values of the Tether API registration and what they grant: team permissions in the desktop app (customers: references, 47* or *; empty: every customer), or a Tether Manage role (no team access with it). Grants of a person's roles add up.</p>
            <Table head={["App role value", "Grants", "write", "audit", "sbom", "agent", "Customers", ""]} empty={!Object.keys(draft.roles).length && "No roles: nobody can sign in."}>
              {Object.entries(draft.roles).map(([name, g]) => (
                <RoleRow
                  key={name}
                  name={name}
                  g={g}
                  set={(ng) => edit((d) => ({ ...d, roles: { ...d.roles, [name]: ng } }))}
                  remove={() =>
                    edit((d) => {
                      const roles = { ...d.roles };
                      delete roles[name];
                      return { ...d, roles };
                    })
                  }
                />
              ))}
            </Table>
            <div className="mt-3 flex gap-2">
              <TextField aria-label="New app role value" placeholder="Tether.Customer.4711" value={newRole} onChange={(e) => setNewRole(e.target.value.trim())} />
              <Button
                disabled={!newRole || newRole in draft.roles}
                onClick={() => {
                  edit((d) => ({ ...d, roles: { ...d.roles, [newRole]: {} } }));
                  setNewRole("");
                }}
              >
                <Plus size={16} /> Add role
              </Button>
            </div>
            <p className="mt-2 text-footnote text-muted">{Object.entries(draft.roles).map(([r, g]) => `${r}: ${grantText(g)}`).join(" · ")}</p>
          </Card>
          <Card>
            <h2 className="text-headline font-semibold">Deny list</h2>
            <p className="mt-1 text-caption text-muted">Object ids (oid) refused a sign-in; their sessions end on each relay as soon as it gets this document.</p>
            <ul className="mt-2 flex flex-col gap-1">
              {draft.deny.map((o) => (
                <li key={o} className="flex items-center gap-2 text-caption">
                  <code className="select-text font-mono">{o}</code>
                  <IconButton label={`Remove ${o} from the deny list`} onClick={() => edit((d) => ({ ...d, deny: d.deny.filter((x) => x !== o) }))}>
                    <Trash2 size={14} />
                  </IconButton>
                </li>
              ))}
            </ul>
            <div className="mt-2 flex gap-2">
              <TextField aria-label="Object id to deny" placeholder="00000000-0000-0000-0000-000000000000" value={newDeny} onChange={(e) => setNewDeny(e.target.value.trim())} />
              <Button
                disabled={!newDeny || draft.deny.includes(newDeny)}
                onClick={() => {
                  edit((d) => ({ ...d, deny: [...d.deny, newDeny] }));
                  setNewDeny("");
                }}
              >
                Deny
              </Button>
            </div>
          </Card>
          <Card>
            <div className="flex items-center justify-between">
              <h2 className="text-headline font-semibold">Key entries</h2>
              <Button size="sm" onClick={() => setAdding(true)}>
                <Plus size={16} /> Add key entry
              </Button>
            </div>
            <p className="mt-1 text-caption text-muted">Who works with an own key: services (the bridge, scripts), local accounts with Tether Manage roles and, until everyone signs in, technicians.</p>
            <Table head={["Name", "Fingerprint", "write", "audit", "sbom", "agent", "Customers", "Service", ""]} empty={!draft.members.length && "No key entries."}>
              {draft.members.map((m, i) => (
                <tr key={m.key}>
                  <td>
                    <span className="font-semibold">{m.name}</span>
                    <button type="button" aria-label={`${m.name}: Tether Manage roles`} className="block text-left text-footnote text-muted underline" onClick={() => setRolesOf(i)}>
                      {m.manage?.length ? `Manage: ${manageText(m.manage)}` : "Manage roles…"}
                    </button>
                  </td>
                  <td>
                    <code className="select-text font-mono text-footnote" title={m.key}>
                      {fps[m.key] ?? "…"}
                    </code>
                  </td>
                  {(["write", "audit", "sbom", "agent"] as const).map((k) => (
                    <td key={k}>
                      <Toggle label={`${m.name}: ${k}`} checked={m[k]} disabled={!!m.manage?.length} onChange={(v) => setMember(i, { [k]: v })} />
                    </td>
                  ))}
                  <td>
                    <TextField aria-label={`${m.name}: customers`} disabled={!!m.manage?.length} value={m.customers.join(", ")} onChange={(e) => setMember(i, { customers: patterns(e.target.value) })} />
                  </td>
                  <td>
                    <Toggle label={`${m.name} is a service`} checked={m.service} onChange={(v) => setMember(i, { service: v })} />
                  </td>
                  <td className="text-right">
                    <IconButton label={`Remove ${m.name}`} onClick={() => edit((d) => ({ ...d, members: d.members.filter((_, j) => j !== i) }))}>
                      <Trash2 size={16} />
                    </IconButton>
                  </td>
                </tr>
              ))}
            </Table>
          </Card>
        </fieldset>
      )}
      {rolesOf !== null && draft?.members[rolesOf] && (
        <EditManageRoles
          member={draft.members[rolesOf]}
          onClose={() => setRolesOf(null)}
          onSave={(r) => {
            edit((d) => ({ ...d, members: d.members.map((x, j) => (j === rolesOf ? withManage(x, r) : x)) }));
            setRolesOf(null);
          }}
        />
      )}
      {adding && draft && (
        <AddMember
          members={draft.members}
          onClose={() => setAdding(false)}
          onAdd={(m) => {
            edit((d) => ({ ...d, members: [...d.members, m] }));
            setAdding(false);
          }}
        />
      )}
      {sheet === "propose" && teamDraft && <ProposeSheet kind="team" doc={teamDraft.doc} base={teamDraft.base} stale={stale} check={load} unread={error ?? (loaded?.failed.join("; ") || null)} changes={changes.map((c) => (c.risk ? "Security: " : "") + c.text.replace(/`/g, ""))} onClose={() => setSheet(null)} onDone={() => (setTeamDraft((t) => t && { ...t, proposed: t.doc }), proposals.load())} />}
      {!SERVICE && sheet === "publish" && loaded && draft && (
        <PublishSheet
          title="Sign and publish the team document"
          action="Sign and publish"
          blocked={(mustTick && !ticked) || (mustCompare && !compared) || (stale && !staleOk) || (needs080 && !ok080) || !!notice}
          relayWarning={(r) => (hasManageEntries(draft) && !r.detail?.manage_entries ? "This relay is older than 0.8.0 and refuses this document: update it first." : null)}
          run={async (skip) => {
            const r = await invoke<{ serial: number; relays: RelayResult[] }>("team_publish", { doc: draft, skip, reviewed }).catch(async (e) => {
              await load();
              throw e;
            });
            if (r.relays.some((x) => x.ok) && reviewing) {
              removeProposal(reviewing).then(proposals.load, (e) => toast(`Published, but its proposal is still in the list. ${e.message}`));
              setReviewing(null);
            }
            load(true);
            return r.relays;
          }}
          onClose={() => {
            setSheet(null);
            setTicked(false);
            setCompared(false);
            setStaleOk(false);
            setOk080(false);
          }}
          warning={
            <>
              {reviewing && <p className="text-caption">Proposed by {reviewing.author.name}{reviewing.note ? `: “${reviewing.note}”` : ""}.</p>}
              {out.length > 0 && <p className="text-caption text-warn">Sign-in only: {out.join(", ")} lose team access.</p>}
              <p className="text-caption text-muted">Each relay only knows the document it was given: a relay that does not get this one keeps the old entries and roles.</p>
            </>
          }
        >
          {notice}
          <TeamChangeList changes={changes} />
          {older.map((s) => (
            <p key={s} className="text-caption">{host(s)}: its different roster is replaced by this one</p>
          ))}
          {split.map((s) => (
            <div key={s.server} className="mt-3">
              <p className="mb-1 text-caption text-warn">{host(s.server)} serves another document {loaded.rolled_back ? `(serial ${s.serial})` : "with the same serial"}. Publishing replaces it. Compared with that one:</p>
              <TeamChangeList changes={s.changes} />
            </div>
          ))}
          {stale && <StaleTick what={reviewing ? "proposal" : "draft"} checked={staleOk} onChange={setStaleOk} />}
          {needs080 && (
            <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
              <input type="checkbox" className="mt-0.5" checked={ok080} onChange={(e) => setOk080(e.target.checked)} />
              This is the first document with Tether Manage roles for a key entry. Every relay and every copy of Tether Manage runs 0.8.0 or newer: older ones refuse the document.
            </label>
          )}
          {mustCompare && (
            <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
              <input type="checkbox" className="mt-0.5" checked={compared} onChange={(e) => setCompared(e.target.checked)} />
              I compared the fingerprint with the person, for every added or replaced key above: by phone or in person, not through the way the key came.
            </label>
          )}
          {mustTick && (
            <label className="mt-3 flex items-start gap-2 text-caption font-semibold text-warn">
              <input type="checkbox" className="mt-0.5" checked={ticked} onChange={(e) => setTicked(e.target.checked)} />
              I checked {loaded.previous_key ? "every entry, the sign-in settings" : "the sign-in settings"} and the KeyHolder mapping above: they decide who can sign in and who signs for the organisation.
            </label>
          )}
        </PublishSheet>
      )}
    </>
  );
}
