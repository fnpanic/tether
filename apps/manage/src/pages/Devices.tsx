import { useEffect, useState } from "react";
import { RefreshCw } from "lucide-react";
import { useApp } from "../App";
import { ago, api, invoke, midnight, SERVICE, type Device } from "../lib/ipc";
import { MODE_TEXT, reported, type AccessLoaded, type Mode } from "../lib/access";
import { assignAll, family, gone } from "../lib/devices";
import { paginate } from "../lib/paging";
import { compareVersion } from "../lib/releases";
import { DeviceKeys } from "../components/host-keys";
import { Badge, Button, ErrorText, IconButton, Modal, PageHeader, Pager, Segmented, Select, Sub, Table, TextField } from "../components/ui";

const FAMILY: Record<string, string> = { windows: "Windows", macos: "macOS", linux: "Linux" };
const familyName = (f: string) => FAMILY[f] ?? f;

/** Newest version first. */
const byVersion = (a: string, b: string) => compareVersion(b, a);

export function Devices() {
  const { draft, setDraft, draftReady, live, toast } = useApp();
  const [devices, setDevices] = useState<Device[] | null>(null);
  const [failed, setFailed] = useState<string[]>([]);
  const [q, setQ] = useState("");
  const [when, setWhen] = useState<"all" | "today">("all");
  const [os, setOs] = useState("");
  const [version, setVersion] = useState("");
  const [profile, setProfile] = useState("");
  const [group, setGroup] = useState("");
  const [updates, setUpdates] = useState("");
  /** Where the shown devices go: a group, "-" for none. */
  const [into, setInto] = useState("");
  const [dropping, setDropping] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [page, setPage] = useState(0);
  const [refresh, setRefresh] = useState(0);

  /** The serial of the live access list; null: none, or not known (its page is Team). */
  const [accessSerial, setAccessSerial] = useState<number | null>(null);

  const load = () => {
    invoke<AccessLoaded>("access_load", { keys: [] }).then((a) => setAccessSerial(a?.list?.serial ?? null), () => setAccessSerial(null));
    setError(null);
    setRefresh((n) => n + 1);
    api.devices().then(
      (r) => {
        setDevices(r.devices);
        setFailed(r.failed);
      },
      (e) => setError(e.message),
    );
  };
  useEffect(load, []);

  const all = devices ?? [];
  const today = midnight();
  const activeToday = all.filter((d) => d.last_seen >= today).length;
  const families = [...new Set(all.map((d) => family(d.os)))].sort();
  const versions = [...new Set(all.map((d) => d.version))].sort(byVersion);
  const text = q.trim().toLowerCase();
  const rows = all
    .filter((d) => when === "all" || d.last_seen >= today)
    .filter((d) => !os || family(d.os) === os)
    .filter((d) => !version || d.version === version)
    .filter((d) => !profile || d.profile === profile)
    .filter((d) => !group || (group === "-" ? !draft.assignments[d.uuid] : draft.assignments[d.uuid] === group))
    .filter((d) => !updates || (updates === "-" ? !d.update_state : d.update_state === updates))
    .filter((d) => !text || [d.id, ...(d.ids ?? []), d.uuid, d.profile, d.version, d.os, d.ip, draft.assignments[d.uuid] ?? ""].some((v) => String(v).toLowerCase().includes(text)))
    .sort((a, b) => b.last_seen - a.last_seen);
  const filtered = when !== "all" || os || version || profile || group || updates || text;
  // Back to page 1 whenever the filters change; paginate() clamps if the list shrinks otherwise.
  useEffect(() => setPage(0), [when, os, version, profile, group, updates, text]);
  const pg = paginate(rows, page);

  const assign = (uuid: string, g: string) => {
    const assignments = { ...draft.assignments };
    if (g) assignments[uuid] = g;
    else delete assignments[uuid];
    setDraft({ ...draft, assignments });
  };

  const target = into && into !== "-" && draft.groups[into] ? { name: into, profile: draft.groups[into].profile } : null;
  const step = target || into === "-" ? assignAll(draft.assignments, rows, target) : null;
  const assignShown = () => {
    if (!step) return;
    setDraft({ ...draft, assignments: step.assignments });
    toast(`${step.changed} device${step.changed === 1 ? "" : "s"} ${target ? `put into ${target.name}` : "taken out of their groups"} in the draft. Publish it from the bar above.`);
    setInto("");
  };
  // With a relay missing, its devices would look gone.
  const lost = devices && !failed.length && live && !live.unconfigured.length && draftReady ? gone(draft.assignments, all) : { uuids: [], doubtful: false };
  const dropLost = () => {
    const drop = new Set(lost.uuids);
    setDraft({ ...draft, assignments: Object.fromEntries(Object.entries(draft.assignments).filter(([u]) => !drop.has(u))) });
    setDropping(false);
  };

  const liveSerial = live?.serial ?? null;

  return (
    <>
      <PageHeader title="Devices" sub="Every Tether app that checked in with any relay during the last 180 days. Group changes go into the policy draft; publish them from the bar above.">
        <IconButton label="Refresh" onClick={load}>
          <RefreshCw size={16} />
        </IconButton>
      </PageHeader>

      {!SERVICE && <DeviceKeys devices={all} refresh={refresh} />}

      <div className="mb-3 flex flex-wrap items-center gap-2">
        <TextField className="max-w-56 rounded-full" placeholder="Search ID, uuid, IP…" aria-label="Search devices" value={q} onChange={(e) => setQ(e.target.value)} />
        <Segmented<"all" | "today">
          label="Last seen"
          value={when}
          onChange={setWhen}
          options={[
            { value: "all", label: "All", count: all.length },
            { value: "today", label: "Active today", count: activeToday },
          ]}
        />
        <Select className={`max-w-40 ${os ? "border-accent! font-semibold" : ""}`} aria-label="Operating system" value={os} onChange={(e) => setOs(e.target.value)}>
          <option value="">Any OS</option>
          {families.map((f) => (
            <option key={f} value={f}>
              {familyName(f)} ({all.filter((d) => family(d.os) === f).length})
            </option>
          ))}
        </Select>
        <Select className={`max-w-40 ${version ? "border-accent! font-semibold" : ""}`} aria-label="App version" value={version} onChange={(e) => setVersion(e.target.value)}>
          <option value="">Any version</option>
          {versions.map((v) => (
            <option key={v} value={v}>
              {v} ({all.filter((d) => d.version === v).length})
            </option>
          ))}
        </Select>
        <Select className={`max-w-40 ${profile ? "border-accent! font-semibold" : ""}`} aria-label="Profile" value={profile} onChange={(e) => setProfile(e.target.value)}>
          <option value="">Any profile</option>
          <option value="technician">Technician</option>
          <option value="customer">Customer</option>
        </Select>
        <Select className={`max-w-40 ${group ? "border-accent! font-semibold" : ""}`} aria-label="Group" value={group} onChange={(e) => setGroup(e.target.value)}>
          <option value="">Any group</option>
          <option value="-">No group</option>
          {Object.keys(draft.groups).map((g) => (
            <option key={g}>{g}</option>
          ))}
        </Select>
        <Select className={`max-w-44 ${updates ? "border-accent! font-semibold" : ""}`} aria-label="Update state" value={updates} onChange={(e) => setUpdates(e.target.value)}>
          <option value="">Any update state</option>
          {[...new Set(all.map((d) => d.update_state || "-"))].sort().map((s) => (
            <option key={s} value={s}>
              {s === "-" ? "Not reported" : s} ({all.filter((d) => (d.update_state || "-") === s).length})
            </option>
          ))}
        </Select>
      </div>
      <p className="mb-4 text-caption text-muted">
        {devices ? (
          <>
            Showing <span className="font-semibold text-ink">{rows.length}</span> of {all.length} devices · {activeToday} active today (last seen since 00:00 local time)
            {liveSerial != null && ` · ${all.filter((d) => d.serial < liveSerial).length} not on the live policy (serial ${liveSerial}) yet`}
            {accessSerial != null && ` · access list ${accessSerial} reported by ${reported(all, accessSerial).done} of ${all.length}, as the relays pass it on`}
            {filtered && (
              <button
                className="ml-2 text-accent"
                onClick={() => {
                  setQ("");
                  setWhen("all");
                  setOs("");
                  setVersion("");
                  setProfile("");
                  setGroup("");
                  setUpdates("");
                }}
              >
                Clear filters
              </button>
            )}
          </>
        ) : (
          "Reading devices from every relay…"
        )}
      </p>
      {!!rows.length && draftReady && (
        <div className="mb-4 flex flex-wrap items-center gap-2 text-caption">
          <span>Group of all {rows.length} devices shown:</span>
          <Select className="max-w-60" aria-label="Group for all devices shown" value={into} onChange={(e) => setInto(e.target.value)}>
            <option value="">Choose a group…</option>
            <option value="-">No group</option>
            {Object.entries(draft.groups).map(([g, x]) => (
              <option key={g} value={g}>
                {g} ({x.profile})
              </option>
            ))}
          </Select>
          {step && (
            <>
              <Button size="sm" disabled={!step.changed} onClick={assignShown}>
                {target ? `Assign ${step.changed} device${step.changed === 1 ? "" : "s"}` : `Take ${step.changed} out of their groups`}
              </Button>
              {step.skipped > 0 && <span className="text-muted">{step.skipped} left out: {target?.name} is for {target?.profile} devices.</span>}
            </>
          )}
        </div>
      )}
      {lost.uuids.length > 0 && (
        <p className="mb-4 text-caption text-muted">
          {lost.uuids.length} of {Object.keys(draft.assignments).length} group assignments {lost.uuids.length === 1 ? "is for a device" : "are for devices"} no relay lists.{" "}
          {lost.doubtful ? (
            "With so many missing, a relay may have lost its device list. The devices come back as they check in."
          ) : (
            <button className="text-accent" onClick={() => setDropping(true)}>
              Remove from the draft…
            </button>
          )}
        </p>
      )}
      {dropping && !lost.doubtful && lost.uuids.length > 0 && (
        <Modal onClose={() => setDropping(false)} width={520}>
          <h2 className="text-headline font-semibold">
            Remove {lost.uuids.length} group assignment{lost.uuids.length === 1 ? "" : "s"}?
          </h2>
          <p className="mt-2 text-callout text-muted">
            No relay lists these devices. Relays forget a device 180 days after it last checked in, or sooner when their list is full. One that is still in use loses the rules of its group, restrictions included, once you publish the draft.
          </p>
          <ul className="mt-4 max-h-60 select-text overflow-y-auto font-mono text-footnote text-muted" tabIndex={0} aria-label="Devices no relay lists">
            {lost.uuids.map((u) => (
              <li key={u}>
                {u} · {draft.assignments[u]}
              </li>
            ))}
          </ul>
          <div className="mt-6 flex justify-end gap-2">
            <Button onClick={() => setDropping(false)}>Cancel</Button>
            <Button variant="danger" onClick={dropLost}>
              Remove from the draft
            </Button>
          </div>
        </Modal>
      )}
      <div className="mb-4 flex flex-col gap-1">
        <ErrorText error={error} />
        {failed.map((f) => (
          <ErrorText key={f} error={`Devices of one relay are missing: ${f}`} />
        ))}
      </div>
      <Table head={["Device", "App", "Policy", "Last seen", "Group"]} empty={devices && !rows.length ? (filtered ? "No device matches the filters." : "No device has checked in yet.") : false}>
        {pg.items.map((d) => {
          const groups = Object.entries(draft.groups).filter(([, g]) => g.profile === d.profile);
          const stale = liveSerial != null && d.serial < liveSerial;
          return (
            <tr key={d.uuid}>
              <td>
                <p className={d.ids ? "font-mono" : "whitespace-nowrap font-mono"}>{(d.ids ?? [d.id]).join(" or ") || "–"}</p>
                {d.ids && <p className="text-footnote text-warn">Relays know different keys for it: any of this row may be made up.</p>}
                <p className="select-text break-all font-mono text-footnote text-muted">{d.uuid}</p>
              </td>
              <td>
                <p className="capitalize">{d.profile}</p>
                <Sub>
                  {d.version} · {d.os}
                </Sub>
                {d.update_state === "failed" && <Badge tone="warn">Update{d.update_version ? ` to ${d.update_version}` : ""} failed</Badge>}
              </td>
              <td>
                <span className="flex items-center gap-1.5">
                  {d.serial}
                  {liveSerial != null &&
                    (stale ? (
                      <Badge tone="warn" title={`Live is serial ${liveSerial}. The device picks it up at its next policy check.`}>
                        Stale
                      </Badge>
                    ) : (
                      <Badge tone="ok">Current</Badge>
                    ))}
                </span>
                {!!d.access?.serial && (
                  <Sub>
                    Access list {d.access.serial}: {(MODE_TEXT[d.access.mode as Mode] ?? d.access.mode).toLowerCase()}
                  </Sub>
                )}
              </td>
              <td>
                <p className="whitespace-nowrap" title={new Date(d.last_seen * 1000).toLocaleString()}>
                  {ago(d.last_seen)}
                </p>
                <Sub mono>{d.ip}</Sub>
              </td>
              <td>
                <Select className="min-w-36" disabled={!draftReady} aria-label={`Group of ${d.id || d.uuid}`} value={draft.assignments[d.uuid] ?? ""} onChange={(e) => assign(d.uuid, e.target.value)}>
                  <option value="">No group</option>
                  {groups.map(([name]) => (
                    <option key={name}>{name}</option>
                  ))}
                </Select>
              </td>
            </tr>
          );
        })}
      </Table>
      <Pager {...pg} onPage={setPage} noun="devices" />
    </>
  );
}
