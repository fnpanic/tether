import { useState } from "react";
import { Button } from "./ui";
import { closeWindow, invoke } from "../lib/ipc";
import { t } from "../lib/lang";
import { errorText } from "../lib/policy";

/** Another key answered under the ID of a known computer, and the core stopped (its `host_key.rs`). Only the
 *  fingerprint the computer itself shows lets the new key in; the received one is never shown here. */
export function KeyForm({ sessionKey: key, onTrusted, className = "" }: { sessionKey: string; onTrusted: () => void; className?: string }) {
  const [typed, setTyped] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      className={`text-left ${className}`}
      onSubmit={(e) => {
        e.preventDefault();
        setError(null);
        invoke<boolean>("session_trust_key", { key, typed }).then((ok) => (ok ? onTrusted() : setError(t("key.wrong"))), (e) => setError(errorText(e)));
      }}
    >
      <div role="alert">
        <div className="text-callout font-semibold text-danger">{t("core.title.key")}</div>
        <p className="mt-1.5 text-caption">{t("core.key.changed")}</p>
      </div>
      <p className="mt-3 text-caption">{t("key.how")}</p>
      <p className="mt-3 text-caption">{t("key.nobody")}</p>
      <label className="mt-4 block text-caption opacity-70" htmlFor="key-line">
        {t("key.label")}
      </label>
      <input
        id="key-line"
        autoFocus
        autoComplete="off"
        spellCheck={false}
        value={typed}
        onChange={(e) => setTyped(e.target.value)}
        className="mt-2 h-12 w-full rounded-xl border border-current/20 bg-transparent px-4 font-mono text-callout outline-none transition focus:border-accent"
      />
      {error && (
        // In the smallest window it would stand below the edge.
        <div role="alert" ref={(e) => e?.scrollIntoView({ block: "nearest" })} className="mt-2 text-caption text-danger">
          {error}
        </div>
      )}
      <div className="mt-5 flex gap-2">
        <Button type="button" variant="ghost" className="flex-1 !text-current" onClick={closeWindow}>
          {t("cancel")}
        </Button>
        <Button type="submit" variant="primary" className="flex-1" disabled={typed.replace(/[\s-]/g, "").length < 16}>
          {t("key.trust")}
        </Button>
      </div>
    </form>
  );
}
