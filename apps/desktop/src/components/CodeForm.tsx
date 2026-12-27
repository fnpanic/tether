import { useState } from "react";
import { Button } from "./ui";
import { invoke } from "../lib/ipc";
import { t } from "../lib/lang";
import { errorText } from "../lib/policy";

/** The host accepted the password and wants the code of its two-factor authentication. */
export function CodeForm({ sessionKey: key, wrong, onSent, className = "" }: { sessionKey: string; wrong: boolean; onSent: () => void; className?: string }) {
  const [code, setCode] = useState("");
  const [error, setError] = useState<string | null>(null);
  return (
    <form
      className={`text-left ${className}`}
      onSubmit={(e) => {
        e.preventDefault();
        if (code.length !== 6) return;
        setError(null);
        invoke("session_2fa", { key, code }).then(() => (setCode(""), onSent()), (e) => setError(errorText(e)));
      }}
    >
      <label className={`text-caption ${wrong ? "text-danger" : "opacity-70"}`} htmlFor="code">
        {t(wrong ? "login.code.wrong" : "login.code")}
      </label>
      <input
        id="code"
        autoFocus
        inputMode="numeric"
        autoComplete="one-time-code"
        value={code}
        onChange={(e) => setCode(e.target.value.replace(/[^0-9]/g, "").slice(0, 6))}
        className="mt-2 h-12 w-full rounded-xl border border-current/20 bg-transparent px-4 font-mono text-callout tracking-[0.3em] outline-none transition focus:border-accent"
      />
      {error && (
        <div role="alert" className="mt-2 text-caption text-danger">
          {error}
        </div>
      )}
      <Button type="submit" variant="primary" className="mt-5 w-full" disabled={code.length !== 6}>
        {t("login.connect")}
      </Button>
    </form>
  );
}
