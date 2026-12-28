// The note after a session (src-tauri/src/note.rs): a window of its own that opens once the session has ended, or from
// the organisation log of a computer. Only the Save button sends anything, not Enter: the window can appear while
// somebody types elsewhere, and nobody can delete a note. A failed one keeps what was typed.
import { useId, useState, type ReactNode } from "react";
import { closeWindow, formatId, invoke } from "../lib/ipc";
import { t } from "../lib/lang";
import { clean } from "../lib/hosts/sbom";
import { errorText } from "../lib/policy";
import { Button, Segmented, TextField, TitleBar } from "../components/ui";

function Field({ label, children }: { label: string; children: (id: string) => ReactNode }) {
  const id = useId();
  return (
    <div>
      <label htmlFor={id} className="mb-1 block text-footnote font-semibold text-muted">
        {label}
      </label>
      {children(id)}
    </div>
  );
}

export function Note({ params }: { params: URLSearchParams }) {
  const id = params.get("id") ?? "";
  const given = params.get("name");
  const name = given && given !== id ? given : formatId(id);
  // The relay's own reference for this computer; without one the technician types it, once per computer.
  const known = params.get("customer") ?? "";
  const kept = `note-customer:${id}`;
  const [customer, setCustomer] = useState(() => localStorage.getItem(kept) ?? "");
  const [reference, setReference] = useState("");
  const [outcome, setOutcome] = useState<"" | "solved" | "open" | "follow-up">("");
  const [text, setText] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Pasted text often has invisible characters: note.rs drops them before it sends, so they count for nothing here.
  const plain = (s: string) => clean(s, 500).trim();
  const typed = known ? "" : plain(customer);
  const wrong = !/^[A-Za-z0-9._-]{0,32}$/.test(typed);

  const heading = useId();
  const save = async () => {
    setBusy(true);
    setError(null);
    try {
      await invoke("session_note", { note: { tether_id: id, session: params.get("session"), reference, outcome, text, customer: typed } });
      if (typed) localStorage.setItem(kept, typed);
      await closeWindow();
    } catch (e) {
      setError(t("note.failed", { why: errorText(e) }));
    }
    setBusy(false);
  };

  return (
    <div className="flex h-full flex-col bg-canvas text-ink">
      <TitleBar />
      <form
        aria-labelledby={heading}
        className="flex min-h-0 flex-1 flex-col gap-4 overflow-y-auto px-6 pb-6"
        onSubmit={(e) => e.preventDefault()}
      >
        {/* What is typed while a relay stores the note would be lost with the window. */}
        <fieldset disabled={busy} className="contents">
          <div id={heading}>
            <h1 className="break-words text-headline font-semibold">{t("note.title", { name })}</h1>
            {name !== formatId(id) && <div className="font-mono text-footnote text-muted">{formatId(id)}</div>}
            {params.get("again") && <p className="mt-1 text-caption text-muted">{t("note.again")}</p>}
          </div>
          <Field label={t("note.reference")}>{(i) => <TextField id={i} autoFocus maxLength={64} value={reference} onChange={(e) => setReference(e.target.value)} className="!h-9" />}</Field>
          <div role="group" aria-label={t("note.outcome")}>
            <div className="mb-1 text-footnote font-semibold text-muted">{t("note.outcome")}</div>
            <div className="flex">
              <Segmented
                value={outcome}
                onChange={setOutcome}
                options={[
                  { value: "solved", label: t("note.solved") },
                  { value: "open", label: t("note.open") },
                  { value: "follow-up", label: t("note.followup") },
                ]}
              />
            </div>
          </div>
          <Field label={t("note.text")}>
            {(i) => (
              <>
                <textarea
                  id={i}
                  aria-describedby={`${i}h`}
                  maxLength={500}
                  rows={4}
                  value={text}
                  onChange={(e) => setText(e.target.value)}
                  className="block w-full resize-none rounded-xl border border-hairline bg-parchment px-4 py-2 text-callout outline-none focus-visible:border-focus"
                />
                <p id={`${i}h`} className="mt-1 text-footnote text-muted">
                  {t("note.text.hint")}
                </p>
              </>
            )}
          </Field>
          {known ? (
            <div className="text-caption">
              <span className="text-footnote font-semibold text-muted">{t("note.customer")}</span> <span className="select-text">{known}</span>
            </div>
          ) : (
            <Field label={t("note.customer")}>
              {(i) => (
                <>
                  <TextField id={i} aria-describedby={`${i}h`} aria-invalid={wrong} maxLength={32} value={customer} onChange={(e) => setCustomer(e.target.value)} className="!h-9" />
                  <p id={`${i}h`} className={`mt-1 text-footnote ${wrong ? "text-danger" : "text-muted"}`}>
                    {t("note.customer.hint")}
                  </p>
                </>
              )}
            </Field>
          )}
          {error && (
            <p role="alert" className="select-text text-caption text-danger">
              {error}
            </p>
          )}
          <div className="mt-auto flex flex-wrap justify-end gap-2">
            <Button type="button" onClick={closeWindow}>
              {t("note.close")}
            </Button>
            <Button type="button" variant="primary" disabled={wrong || !(plain(reference) || outcome || plain(text))} onClick={save}>
              {t("note.save")}
            </Button>
          </div>
        </fieldset>
      </form>
    </div>
  );
}
