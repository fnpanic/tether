import { useState } from "react";
import { ask, open, save } from "@tauri-apps/plugin-dialog";
import { useApp } from "../App";
import { invoke } from "../lib/ipc";
import { Button, Card, CopyField, ErrorText, Label, PageHeader, TextField } from "../components/ui";
import { ServerKey } from "../components/server-key";

export function Keys() {
  const { state, reload, toast } = useApp();
  const [importPass, setImportPass] = useState("");
  const [pass, setPass] = useState({ old: "", next: "", again: "" });
  const [error, setError] = useState<string | null>(null);

  const run = async (f: () => Promise<unknown>, ok: string) => {
    setError(null);
    try {
      await f();
      toast(ok);
      await reload();
    } catch (e: any) {
      setError(e.message);
    }
  };

  return (
    <>
      <PageHeader title="Keys" sub="Private keys never leave this PC. Only the public halves below are meant to be copied. Relays are set on Status and relays." />
      <div className="flex flex-col gap-6">
        <Card>
          <h2 className="text-headline font-semibold">Admin public key</h2>
          <p className="mb-3 mt-1 text-caption text-muted">
            Put this into the server's <code className="font-mono">ADMIN_PUB_KEY</code> (/etc/tether/api.env) and into <code className="font-mono">TETHER_ADMIN_PUB_KEY</code> when building the apps.
          </p>
          <CopyField label="admin public key" value={state.admin_pub ?? ""} />
          <h2 className="mt-6 text-headline font-semibold">Update signing public key</h2>
          <p className="mb-3 mt-1 text-caption text-muted">
            For the build variable <code className="font-mono">TETHER_UPDATER_PUB_KEY</code> (technician app and customer module).
          </p>
          <CopyField label="update public key" value={state.updater_pub ?? ""} />
        </Card>

        <ServerKey />

        <Card>
          <h2 className="text-headline font-semibold">Backup</h2>
          <p className="mt-1 text-caption text-muted">
            The backup is encrypted with your current passphrase. Without it, no one can use the keys and you cannot publish policies or updates. It also holds server keys generated here: export it again after generating one. Keys are stored in {state.data_dir}.
          </p>
          <p className="mt-2 text-caption text-muted">
            It holds only the keys. The relay list, page texts, CDN settings and templates, custom apps, records of enrolment grants and the copies of what this PC published last are other files in that folder: copy the whole folder as well, and keep the copy as private as the keys.
          </p>
          <div className="mt-4 flex flex-wrap items-end gap-2">
            <Button
              onClick={async () => {
                const p = await save({ defaultPath: "tether-manage-keys.tmkeys", filters: [{ name: "Tether Manage key backup", extensions: ["tmkeys"] }] });
                if (p) run(() => invoke("keys_export", { path: p }), "Backup saved");
              }}
            >
              Export backup…
            </Button>
            <div className="ml-auto flex items-end gap-2">
              <Label text="Import: passphrase of the backup">
                <TextField type="password" autoComplete="off" value={importPass} onChange={(e) => setImportPass(e.target.value)} />
              </Label>
              <Button
                variant="danger"
                disabled={!importPass}
                onClick={async () => {
                  const f = await open({ filters: [{ name: "Tether Manage key backup", extensions: ["tmkeys", "json"] }] });
                  if (typeof f !== "string") return;
                  setError(null);
                  try {
                    const differ = await invoke<string[]>("keys_import_check", { path: f, passphrase: importPass });
                    if (!(await ask([...differ, "Importing replaces the keys on this PC. Devices only trust the new keys if their public keys are deployed. The current keys are kept as a file in the data folder. Continue?"].join("\n\n"), { title: "Replace keys", kind: "warning" }))) return;
                    const kept = await invoke<string | null>("keys_import", { path: f, passphrase: importPass });
                    setImportPass("");
                    toast(kept ? `Keys imported. The previous keys are kept as ${kept}` : "Keys imported");
                    await reload();
                  } catch (e: any) {
                    setError(e.message);
                  }
                }}
              >
                Import backup…
              </Button>
            </div>
          </div>
        </Card>
        <Card>
          <h2 className="text-headline font-semibold">Passphrase</h2>
          <p className="mt-1 text-caption text-muted">
            Encrypts the keys on this PC with a new passphrase; the keys stay the same. Backups and copies made before keep the old passphrase: export a new backup and destroy the old ones. If someone may have the keys and the old passphrase, change the keys instead (docs/management.md, "Changing the admin key").
          </p>
          <form
            className="mt-4 flex flex-wrap items-end gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              if (pass.next !== pass.again) return setError("The new passphrases do not match.");
              run(async () => {
                await invoke("keys_passphrase", { old: pass.old, new: pass.next });
                setPass({ old: "", next: "", again: "" });
              }, "Passphrase changed. Export a new backup now.");
            }}
          >
            <Label text="Current passphrase">
              <TextField type="password" autoComplete="current-password" value={pass.old} onChange={(e) => setPass({ ...pass, old: e.target.value })} />
            </Label>
            <Label text="New passphrase (at least 8 characters)">
              <TextField type="password" autoComplete="new-password" value={pass.next} onChange={(e) => setPass({ ...pass, next: e.target.value })} />
            </Label>
            <Label text="Repeat new passphrase">
              <TextField type="password" autoComplete="new-password" value={pass.again} onChange={(e) => setPass({ ...pass, again: e.target.value })} />
            </Label>
            <Button type="submit" disabled={!pass.old || !pass.next || !pass.again}>
              Change passphrase
            </Button>
          </form>
        </Card>
        <ErrorText error={error} />
      </div>
    </>
  );
}
