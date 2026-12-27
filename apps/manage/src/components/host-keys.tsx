// "Device keys" on the Devices page: devices that ask for a known ID with another key
// (docs/encryption.md, section 8), and the approval of a key holder.
import { useEffect, useState } from "react";
import { useApp } from "../App";
import { allowedText, keyless, keyRows, lacking, resultText, shortCode, stillAsking, tookNewId, type KeyRow } from "../lib/hostkeys";
import { ago, api, host, visible, when, type Device, type HostKeyRelay, type RelayResult } from "../lib/ipc";
import { RelayResults } from "./publish";
import { Badge, Button, ErrorText, Modal, Sub, Table } from "./ui";

const plain = (id: string) => id.replace(/\s+/g, "");

export function DeviceKeys({ devices, refresh }: { devices: Device[]; refresh: number }) {
  const { can } = useApp();
  const [relays, setRelays] = useState<HostKeyRelay[]>([]);
  const [allow, setAllow] = useState<KeyRow | null>(null);
  const [sent, setSent] = useState<RelayResult[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The device list says it when no relay answers at all.
  const load = () => void api.hostKeys().then(setRelays, () => setRelays([]));
  useEffect(load, [refresh]);

  const rows = keyRows(relays);
  const missing = lacking(relays);
  const noKey = keyless(relays);
  if (!rows.length && !missing.length && !relays.some((r) => r.mode === "enforce" && r.admin_key === false)) return null;
  const now = Date.now() / 1000;
  const sign = can("sign");
  const send = () =>
    api.sendHostKeys().then(
      (r) => {
        setSent(r);
        load();
      },
      (e) => setError(e.message),
    );

  return (
    <section className="mb-6 rounded-xl border border-hairline p-4" aria-label="Device keys">
      <h2 className="text-callout font-semibold">Device keys</h2>
      <p className="mt-1 text-caption text-muted">
        These devices ask for an ID that a relay knows with another key: usually after Tether or the system was reinstalled. Allow one only after you compared its code.
      </p>
      <p className="mt-1 text-caption text-muted">{relays.map((r) => `${host(r.server)}: ${r.old ? "needs the relay update" : r.error ? "no answer" : r.mode === "enforce" ? "refuses changed keys" : r.mode === "count" ? "only counts changed keys" : "its hbbs needs the relay update"}`).join(" · ")}</p>
      {noKey.map((r) => (
        <p key={r} className="mt-1 text-caption text-warn">
          Relay {host(r)} has no admin key: it cannot take approvals.
        </p>
      ))}
      {missing.length > 0 && (
        <div className="mt-2 flex flex-wrap items-center gap-2 text-caption text-warn">
          <span>{missing.map(host).join(", ")} does not have every approval.</span>
          <Button size="sm" disabled={!sign} title={sign ? undefined : "Unlock the keys first"} onClick={send}>
            Send to all relays
          </Button>
        </div>
      )}
      <ErrorText error={error} />
      {sent && (
        <div className="mt-2">
          <RelayResults results={sent} ok={() => "has every approval"} />
        </div>
      )}
      {rows.length > 0 && (
        <div className="mt-3">
          <Table head={["ID", "Asking device", "Result", "Seen"]}>
            {rows.map((r) => {
              const d = devices.find((x) => plain(x.id) === r.id);
              return (
                <tr key={`${r.id} ${r.device}`}>
                  <td>
                    <p className="whitespace-nowrap font-mono">{visible(r.id)}</p>
                    <Sub>{d ? `${visible(d.version)}, last seen ${ago(d.last_seen)} from ${d.ip === r.ip ? "the same IP" : visible(d.ip)}` : "not in the device list"}</Sub>
                  </td>
                  <td>
                    <p className="select-text whitespace-nowrap font-mono">{shortCode(r.device)}</p>
                    <Sub>registered: {shortCode(r.held) || "–"}</Sub>
                    {r.client !== "tether" && <Sub>{r.client === "quick" ? "TetherQS" : "an app before 0.7.2"}</Sub>}
                  </td>
                  <td>
                    <Badge tone={r.allowed ? "ok" : "warn"}>{resultText(r)}</Badge>
                    <Sub>{r.relays.map(host).join(", ")}</Sub>
                    {!r.allowed && (
                      <Button size="sm" className="mt-1" disabled={!sign} title={sign ? undefined : "Unlock the keys first"} onClick={() => setAllow(r)}>
                        Allow this device…
                      </Button>
                    )}
                  </td>
                  <td>
                    <p className="whitespace-nowrap" title={when(r.last)}>
                      {stillAsking(r, now) ? "still asking" : ago(r.last)}
                    </p>
                    <Sub>
                      first {ago(r.first)} · {visible(r.ip)}
                    </Sub>
                  </td>
                </tr>
              );
            })}
          </Table>
        </div>
      )}
      {allow && (
        <AllowDevice
          row={allow}
          noKey={noKey}
          onClose={() => {
            setAllow(null);
            load();
          }}
        />
      )}
    </section>
  );
}

function AllowDevice({ row, noKey, onClose }: { row: KeyRow; noKey: string[]; onClose: () => void }) {
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [results, setResults] = useState<RelayResult[] | null>(null);
  const go = () => {
    setBusy(true);
    setError(null);
    api
      .allowDevice(row.id, row.device)
      .then(setResults, (e) => setError(e.message))
      .finally(() => setBusy(false));
  };
  return (
    <Modal
      onClose={onClose}
      width={520}
      title={<h2 className="text-headline font-semibold">Allow this device to use ID {visible(row.id)}</h2>}
      footer={
        <div className="flex justify-end gap-2">
          <Button onClick={onClose}>{results ? "Done" : "Cancel"}</Button>
          {!results && (
            <Button variant="primary" disabled={busy} onClick={go}>
              {busy ? "Sending…" : "Allow this device"}
            </Button>
          )}
        </div>
      }
    >
      {results ? (
        <RelayResults results={results} ok={(r) => (noKey.includes(r.server) ? "stored, but without an admin key its hbbs ignores it: the device stays refused there" : allowedText(row))} />
      ) : (
        <div className="flex flex-col gap-3 text-caption">
          <p className="select-text font-mono text-headline">{shortCode(row.device)}</p>
          <p>Compare this code with the one shown on the device. After this, only that device can use the ID.</p>
          <p>When the device is Ready again, ask for the first line of its fingerprint too (Settings › Security): technicians who know this computer need it once.</p>
          {row.online && <p className="text-warn">A device with this ID is online now. This is probably a different device: let it take a new ID instead.</p>}
          {row.result === "other_machine" && <p className="text-warn">This may be a copy of the device, or a stranger. Allow it only if the code matches the one on the right device.</p>}
          {tookNewId(row) &&
            (row.client === "quick" ? (
              <p className="text-warn">TetherQS takes a new ID when a relay refuses it. It does not come back to this one.</p>
            ) : (
              <p className="text-warn">
                The device has probably taken a new ID already. To give it this one, run <span className="select-text font-mono">Tether.exe --set-id {visible(row.id)}</span> there as administrator{row.client === "old" ? ", after an update to 0.7.2 or later" : ""}.
              </p>
            ))}
          {noKey.length > 0 && <p className="text-warn">{noKey.map(host).join(", ")} cannot use the approval: no admin key there.</p>}
          <ErrorText error={error} />
        </div>
      )}
    </Modal>
  );
}
