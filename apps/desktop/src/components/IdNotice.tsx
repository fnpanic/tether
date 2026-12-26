import { useState } from "react";
import { X } from "lucide-react";
import { api, formatId, type Status } from "../lib/ipc";
import { t } from "../lib/lang";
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
        <span className="flex-1">{t("id.moved")}</span>
        <IconButton label={t("close")} onClick={() => setClosed(true)}>
          <X size={16} />
        </IconButton>
      </div>
    );
  return (
    <div role="alert" data-testid="id-notice" className="mb-6 rounded-2xl border border-warn/40 bg-warn/10 px-5 py-4">
      <div className="text-callout font-semibold">{t("id.refused")}</div>
      <div className="mt-1 text-caption text-muted">
        {state === "held-partly"
          ? t("id.refused.partly", { id: formatId(s.id) })
          : t("id.refused.all", { id: formatId(s.id) })}
        {t("id.refused.ask")}{" "}
        <span className="select-text whitespace-nowrap font-mono text-ink">{code}</span>{t("id.refused.or")}
      </div>
      <div className="mt-3 flex flex-wrap items-center gap-2">
        <Button size="sm" variant="secondary" onClick={() => copyText(code, t("code.copied"), onToast)}>
          {t("code.copy")}
        </Button>
        {ask ? (
          <>
            <span className="text-caption">{t("id.replace.ask", { id: formatId(s.id) })}</span>
            <Button size="sm" variant="secondary" onClick={() => api.takeNewId().then(() => setAsk(false), (e) => onToast(errorText(e)))}>
              {t("id.replace")}
            </Button>
            <Button size="sm" variant="ghost" onClick={() => setAsk(false)}>
              {t("cancel")}
            </Button>
          </>
        ) : (
          <Button size="sm" variant="secondary" onClick={() => setAsk(true)}>
            {t("id.new")}
          </Button>
        )}
      </div>
    </div>
  );
}
