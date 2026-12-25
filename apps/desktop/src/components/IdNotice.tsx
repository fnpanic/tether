import { useState } from "react";
import { X } from "lucide-react";
import { api, formatId, type Status } from "../lib/ipc";
import { errorText } from "../lib/policy";
import { Button, copyText, IconButton } from "./ui";

/** A server knows this device's ID as another device (docs/encryption.md, section 8): the ID waits for
 *  the administrator, or was replaced. */
export function IdNotice({ s, onToast }: { s: Status | null; onToast: (m: string) => void }) {
  const [ask, setAsk] = useState(false);
  const [closed, setClosed] = useState(false);
  const [state, ...rest] = (s?.id_notice ?? "").split(" ");
  const code = rest.join(" ");
  if (!s || !state || (state === "moved" && closed)) return null;
  if (state === "moved")
    return (
      <div role="status" data-testid="id-notice" className="mb-6 flex items-center gap-2 rounded-2xl border border-hairline bg-tile py-3 pl-5 pr-3 text-caption">
        <span className="flex-1">This device has a new ID, because the server knows the old one as another device.</span>
        <IconButton label="Close" onClick={() => setClosed(true)}>
          <X size={16} />
        </IconButton>
      </div>
    );
  return (
    <div role="alert" data-testid="id-notice" className="mb-6 rounded-2xl border border-warn/40 bg-warn/10 px-5 py-4">
      <div className="text-callout font-semibold">Your ID was refused</div>
      <div className="mt-1 text-caption text-muted">
        {state === "held-partly"
          ? `One of your servers knows ID ${formatId(s.id)} as another device; you can still be reached through the other one. `
          : `Your server knows ID ${formatId(s.id)} as another device, so others cannot reach this one under it. `}
        This happens after Tether or the system was reinstalled. Ask your administrator to allow this device: <span className="select-text whitespace-nowrap font-mono text-ink">{code}</span>. Or take a new ID: technicians then need the new
        one.
      </div>
      <div className="mt-3 flex items-center gap-2">
        <Button size="sm" variant="secondary" onClick={() => copyText(code, "Code copied", onToast)}>
          Copy code
        </Button>
        {ask ? (
          <>
            <span className="text-caption">Replace ID {formatId(s.id)}? It cannot be taken back.</span>
            <Button size="sm" variant="secondary" onClick={() => api.takeNewId().then(() => setAsk(false), (e) => onToast(errorText(e)))}>
              Replace ID
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setAsk(false)}>
              Cancel
            </Button>
          </>
        ) : (
          <Button size="sm" variant="secondary" onClick={() => setAsk(true)}>
            Use a new ID
          </Button>
        )}
      </div>
    </div>
  );
}
