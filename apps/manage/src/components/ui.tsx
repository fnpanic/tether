// Shared primitives, copied from apps/desktop/src/components/ui.tsx. Visual rules: /DESIGN.md.
import { type ButtonHTMLAttributes, type ReactNode, isValidElement, useEffect, useId, useRef, useState } from "react";
import { Check, ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight, Copy } from "lucide-react";

type Variant = "primary" | "secondary" | "utility" | "pearl" | "ghost" | "danger";

export function Button({
  variant = "pearl",
  size = "md",
  className = "",
  ...rest
}: ButtonHTMLAttributes<HTMLButtonElement> & { variant?: Variant; size?: "sm" | "md" | "lg" }) {
  const v: Record<Variant, string> = {
    primary: "rounded-full bg-accent text-on-accent hover:brightness-110",
    secondary: "rounded-full border border-accent text-accent hover:bg-accent/10",
    utility: "rounded-md bg-ink text-canvas hover:opacity-90",
    pearl: "rounded-xl border border-hairline bg-tile-2 text-ink-80 hover:bg-parchment",
    ghost: "rounded-full text-muted hover:bg-parchment hover:text-ink",
    danger: "rounded-xl border border-hairline bg-tile-2 text-danger hover:bg-parchment",
  };
  const s = { sm: "h-8 px-3.5 text-caption", md: "h-9 px-5 text-callout", lg: "h-11 px-[22px] text-callout" }[size];
  return (
    <button
      className={`inline-flex shrink-0 select-none items-center justify-center gap-2 whitespace-nowrap font-normal disabled:pointer-events-none disabled:opacity-40 ${v[variant]} ${s} ${className}`}
      {...rest}
    />
  );
}

export function IconButton({ label, className = "", ...rest }: ButtonHTMLAttributes<HTMLButtonElement> & { label: string }) {
  return (
    <button
      aria-label={label}
      title={label}
      className={`grid h-9 w-9 shrink-0 place-items-center rounded-full text-muted hover:bg-parchment hover:text-ink ${className}`}
      {...rest}
    />
  );
}

export function Toggle({ checked, onChange, label, disabled }: { checked: boolean; onChange: (v: boolean) => void; label: string; disabled?: boolean }) {
  return (
    <button
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={`relative h-6 w-10 shrink-0 rounded-full disabled:opacity-40 ${checked ? "bg-accent" : "bg-faint"}`}
    >
      <span className={`absolute left-0.5 top-0.5 h-5 w-5 rounded-full bg-white transition-transform duration-150 ${checked ? "translate-x-4" : ""}`} />
    </button>
  );
}

/** Selected item: filled accent, on-accent text, semibold — readable at a glance in light and dark. */
export const SELECTED = "bg-accent text-on-accent font-semibold";

export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
  selected = () => SELECTED,
}: {
  value: T;
  options: { value: T; label: string; count?: number }[];
  onChange: (v: T) => void;
  label?: string;
  /** Classes of the selected segment (the policy state control colours "Default" neutrally). */
  selected?: (v: T) => string;
}) {
  return (
    <div className="flex shrink-0 self-start rounded-full border border-hairline bg-parchment p-0.5" role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={value === o.value}
          onClick={() => onChange(o.value)}
          className={`rounded-full px-3 py-1 text-caption ${value === o.value ? selected(o.value) : "text-ink-80 hover:bg-tile-2 hover:text-ink"}`}
        >
          {o.label}
          {o.count != null && <span className={`ml-1.5 text-footnote ${value === o.value ? "opacity-80" : "text-muted"}`}>{o.count}</span>}
        </button>
      ))}
    </div>
  );
}

type Tone = "ok" | "warn" | "danger" | "ink" | "muted";

/** Short status label. Status colours only as text and outline (DESIGN.md). */
export function Badge({ tone = "muted", children, title }: { tone?: Tone; children: ReactNode; title?: string }) {
  const c: Record<Tone, string> = {
    ok: "border-ok/50 text-ok",
    warn: "border-warn/60 text-warn",
    danger: "border-danger/50 text-danger",
    // A state that stands out without blue: blue means "you can act here" (DESIGN.md).
    ink: "border-hairline text-ink",
    muted: "border-hairline text-muted",
  };
  return (
    <span title={title} className={`inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded-sm border px-1.5 text-footnote font-semibold leading-[18px] ${c[tone]}`}>
      {children}
    </span>
  );
}

// Focus: the global 2px focus outline, flush with the field.
const field = "w-full rounded-xl border border-hairline bg-parchment px-3 text-caption text-ink placeholder:text-faint focus-visible:border-focus focus-visible:outline-offset-0";

export function TextField({ className = "", ...rest }: React.InputHTMLAttributes<HTMLInputElement>) {
  // A width from the caller (w-16) replaces w-full; both in one class list, w-full won.
  return <input className={`h-9 ${/(^|\s)w-/.test(className) ? field.replace("w-full ", "") : field} ${className}`} {...rest} />;
}

export function TextArea({ className = "", ...rest }: React.TextareaHTMLAttributes<HTMLTextAreaElement>) {
  return <textarea className={`py-2 ${field} ${className}`} {...rest} />;
}

export function Select({ className = "", ...rest }: React.SelectHTMLAttributes<HTMLSelectElement>) {
  return <select className={`h-9 ${field} ${className}`} {...rest} />;
}

/** Caption, control, hint. A `<label>` only around one text field or select: around a group of
 *  buttons a click on the caption or hint would press the first one, so that is a named group
 *  (a field inside such a group needs its own `aria-label`). */
export function Label({ text, hint, children }: { text: string; hint?: string; children: ReactNode }) {
  const id = useId();
  const input = isValidElement(children) && (children.type === TextField || children.type === TextArea || children.type === Select);
  const Tag = input ? "label" : "div";
  return (
    <Tag className="flex flex-col gap-1.5" {...(input ? {} : { role: "group", "aria-labelledby": id })}>
      <span id={id} className="text-caption font-semibold">
        {text}
      </span>
      {children}
      {hint && <span className="text-footnote text-muted">{hint}</span>}
    </Tag>
  );
}

export function Card({ children, className = "" }: { children: ReactNode; className?: string }) {
  return <section className={`rounded-2xl border border-hairline bg-tile p-6 ${className}`}>{children}</section>;
}

export function PageHeader({ title, sub, children }: { title: string; sub?: string; children?: ReactNode }) {
  return (
    <header className="mb-6 flex items-end justify-between gap-4">
      <div>
        <h1 className="text-title font-semibold">{title}</h1>
        {sub && <p className="mt-1 text-callout text-muted">{sub}</p>}
      </div>
      <div className="flex items-center gap-2">{children}</div>
    </header>
  );
}

/** Secondary line in a table cell (app version under the profile, IP under the host…). */
export function Sub({ children, mono }: { children: ReactNode; mono?: boolean }) {
  return <p className={`text-footnote text-muted ${mono ? "font-mono" : ""}`}>{children}</p>;
}

export function ErrorText({ error }: { error: string | null }) {
  if (!error) return null;
  return (
    <p role="alert" className="flex items-start gap-2 text-caption text-danger">
      <StatusDot tone="danger" className="mt-[7px]" />
      <span className="select-text">{error}</span>
    </p>
  );
}

export function StatusDot({ tone, className = "" }: { tone: "ok" | "warn" | "danger" | "muted"; className?: string }) {
  const c = { ok: "bg-ok", warn: "bg-warn", danger: "bg-danger", muted: "bg-faint" }[tone];
  return <span className={`inline-block h-1.5 w-1.5 shrink-0 rounded-full ${c} ${className}`} />;
}

/** Shows a tick only when the text is in the clipboard (another program can hold it). */
export function CopyButton({ text, label }: { text: string; label: string }) {
  const [state, setState] = useState<"" | "done" | "failed">("");
  return (
    <>
      {state === "failed" && (
        <span role="alert" className="self-center text-footnote text-danger">
          Could not copy. Please try again.
        </span>
      )}
      <IconButton
        label={`Copy ${label}`}
        onClick={() =>
          navigator.clipboard.writeText(text).then(
            () => {
              setState("done");
              setTimeout(() => setState(""), 1200);
            },
            () => setState("failed"),
          )
        }
      >
        {state === "done" ? <Check size={16} /> : <Copy size={16} />}
      </IconButton>
    </>
  );
}

export function CopyField({ value, label }: { value: string; label: string }) {
  return (
    <div className="flex items-center gap-2 rounded-xl border border-hairline bg-parchment py-1 pl-3 pr-1">
      <code className="min-w-0 flex-1 select-text truncate font-mono text-footnote" title={value}>
        {value}
      </code>
      <CopyButton text={value} label={label} />
    </div>
  );
}

/** Sent when a `Modal` opened: a toast already showing moves above it again. */
const MODAL_OPENED = "tether-modal-opened";

/** Transient message at the bottom of the window. */
export function useToast() {
  const [msg, setMsg] = useState<string | null>(null);
  const t = useRef<number>(0);
  const el = useRef<HTMLDivElement>(null);
  // A modal dialog is in the top layer, above any z-index: the toast goes there too (a popover),
  // and again after a dialog that opened later. Without popover support it stays a fixed layer.
  useEffect(() => {
    const d = el.current;
    if (!msg || !d?.showPopover) return;
    const top = () => {
      if (d.matches(":popover-open")) d.hidePopover();
      d.showPopover();
    };
    top();
    window.addEventListener(MODAL_OPENED, top);
    return () => window.removeEventListener(MODAL_OPENED, top);
  }, [msg]);
  const show = (m: string) => {
    setMsg(m);
    clearTimeout(t.current);
    // Long messages stay long enough to read: about 90 ms per character, at least 3 s (as in Tether).
    t.current = window.setTimeout(() => setMsg(null), Math.max(3000, m.length * 90));
  };
  useEffect(() => () => clearTimeout(t.current), []);
  const node = msg ? (
    <div ref={el} popover="manual" role="status" className="pointer-events-none fixed inset-x-0 bottom-8 top-auto z-50 flex h-auto w-auto justify-center overflow-visible bg-transparent">
      <div className="animate-rise rounded-full bg-ink px-5 py-2.5 text-caption text-canvas shadow-float">{msg}</div>
    </div>
  ) : null;
  return { show, node };
}

/**
 * Fits the window: at most its height minus a margin. `title` and `footer` (the action buttons)
 * always stay visible; the content between them scrolls.
 * A native modal dialog: focus stays inside, the page behind is inert, and focus returns to what
 * opened it. Escape and a click outside ask to close; without `onClose` (busy) it stays open.
 * Named by `label`, else by its first `h2`. First focus: `data-autofocus`, else the first control.
 */
export function Modal({ children, onClose, width = 420, title, footer, label }: { children?: ReactNode; onClose?: () => void; width?: number; title?: ReactNode; footer?: ReactNode; label?: string }) {
  const ref = useRef<HTMLDialogElement>(null);
  const id = useId();
  useEffect(() => {
    const d = ref.current!;
    const opener = document.activeElement as HTMLElement | null;
    d.showModal();
    window.dispatchEvent(new Event(MODAL_OPENED));
    d.querySelector<HTMLElement>("[data-autofocus]")?.focus();
    const h = label ? null : d.querySelector("h2");
    if (h) d.setAttribute("aria-labelledby", (h.id ||= id));
    return () => {
      d.close();
      opener?.focus();
    };
  }, []); // eslint-disable-line react-hooks/exhaustive-deps
  // Shorter padding on short windows (1366 × 768 at 150 % is ~512 CSS px tall).
  const pad = "px-8 [@media(max-height:640px)]:px-6";
  const edge = "pt-8 [@media(max-height:640px)]:pt-5";
  const bottom = "pb-8 [@media(max-height:640px)]:pb-5";
  return (
    <dialog
      ref={ref}
      role="dialog"
      aria-label={label}
      style={{ width }}
      className="animate-rise m-auto max-h-none max-w-[92vw] overflow-hidden rounded-2xl border border-hairline bg-tile text-ink shadow-float backdrop:animate-fade backdrop:bg-black/40"
      onCancel={(e) => {
        e.preventDefault();
        onClose?.();
      }}
      // A second Escape closes a dialog whatever `cancel` said: follow it, or reopen one that is busy.
      onClose={() => {
        const d = ref.current;
        if (d && !d.open) onClose ? onClose() : d.showModal();
      }}
      // Only the backdrop has the dialog itself as target (the content fills it).
      onMouseDown={(e) => e.target === e.currentTarget && onClose?.()}
    >
      <div className="flex max-h-[calc(100vh-2rem)] flex-col">
        {title && <div className={`shrink-0 ${pad} ${edge}`}>{title}</div>}
        <div className={`min-h-0 flex-1 overflow-auto ${pad} ${title ? "pt-4" : edge} ${footer ? "pb-1" : bottom}`}>{children}</div>
        {footer && <div className={`shrink-0 ${pad} ${bottom} pt-4`}>{footer}</div>}
      </div>
    </dialog>
  );
}

/** "101–200 of 10,000" and first/previous/next/last; hidden while everything fits on one page. */
export function Pager({ page, pages, from, to, total, onPage, noun = "rows" }: { page: number; pages: number; from: number; to: number; total: number; onPage: (p: number) => void; noun?: string }) {
  if (pages <= 1) return null;
  const n = (x: number) => x.toLocaleString();
  return (
    <nav aria-label={`Pages of ${noun}`} className="mt-3 flex items-center justify-end gap-1 text-caption">
      <span className="mr-2 text-muted">
        {n(from)}–{n(to)} of {n(total)} {noun} · page {page + 1} of {pages}
      </span>
      <IconButton className="disabled:pointer-events-none disabled:opacity-30" label="First page" disabled={page === 0} onClick={() => onPage(0)}>
        <ChevronsLeft size={16} />
      </IconButton>
      <IconButton className="disabled:pointer-events-none disabled:opacity-30" label="Previous page" disabled={page === 0} onClick={() => onPage(page - 1)}>
        <ChevronLeft size={16} />
      </IconButton>
      <IconButton className="disabled:pointer-events-none disabled:opacity-30" label="Next page" disabled={page >= pages - 1} onClick={() => onPage(page + 1)}>
        <ChevronRight size={16} />
      </IconButton>
      <IconButton className="disabled:pointer-events-none disabled:opacity-30" label="Last page" disabled={page >= pages - 1} onClick={() => onPage(pages - 1)}>
        <ChevronsRight size={16} />
      </IconButton>
    </nav>
  );
}

/**
 * Table shell with the list-row look. It must fit its card from the 900 px minimum window up
 * (docs/ui-audit.md): put secondary values under the main one (`Sub`) instead of adding columns.
 */
export function Table({ head, children, empty }: { head: string[]; children: ReactNode; empty?: string | false }) {
  return (
    <div className="overflow-auto rounded-2xl border border-hairline bg-tile">
      <table className="w-full border-collapse text-left text-caption">
        <thead>
          <tr className="border-b border-hairline text-footnote text-muted">
            {head.map((h, i) => (
              <th key={i} className="px-3 py-2.5 font-normal">
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody className="[&>tr:hover]:bg-tile-2 [&>tr]:border-b [&>tr]:border-hairline [&>tr:last-child]:border-0 [&_td]:px-3 [&_td]:py-2">{children}</tbody>
      </table>
      {empty && <p className="px-4 py-8 text-center text-caption text-muted">{empty}</p>}
    </div>
  );
}
