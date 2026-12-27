// Settings → Diagnostics: what support needs to know about this install and its network path.
import { useEffect, useState } from "react";
import { invoke, proxyText } from "../lib/ipc";
import { locale, t } from "../lib/lang";
import { errorText, isOn, usePolicy } from "../lib/policy";
import { Button, StatusDot, TextField, Toggle } from "../components/ui";
import { updateApi, updateLine, type UpdateStatus } from "../components/UpdateCard";

interface Route {
  url: string;
  via_proxy: boolean;
  ok: boolean;
  error: string;
  ms: number;
  at: number;
}

interface Info {
  version: string;
  id: string;
  os: string;
  policy: { serial: number; group: string | null; sources: string[] };
  relay: string;
  proxy: string | null;
  proxyNotice: string;
  dns: { host: string; addrs?: string[]; error?: string; ms: number };
  routes: Route[];
  errors: string[];
  verboseUntil: number;
  logDir: string;
}

function Line({ k, children }: { k: string; children: React.ReactNode }) {
  return (
    <div className="flex gap-4 border-b border-hairline py-2 text-caption last:border-0">
      <div className="w-36 shrink-0 text-muted">{k}</div>
      <div className="min-w-0 flex-1 break-words font-mono text-footnote leading-5">{children}</div>
    </div>
  );
}

function Routes({ routes }: { routes: Route[] }) {
  if (!routes.length) return <div className="py-2 text-caption text-muted">{t("diag.none")}</div>;
  return (
    <table className="w-full text-left text-footnote">
      <thead className="text-muted">
        <tr>
          <th className="py-1.5 font-normal">{t("diag.route")}</th>
          <th className="py-1.5 font-normal">{t("diag.via")}</th>
          <th className="py-1.5 text-right font-normal">{t("diag.time")}</th>
        </tr>
      </thead>
      <tbody>
        {routes.map((r, i) => (
          <tr key={i} className="border-t border-hairline align-top" title={r.error || undefined}>
            <td className="py-1.5 pr-3">
              <span className="flex items-center gap-2">
                <StatusDot tone={r.ok ? "ok" : "danger"} />
                <span className="font-mono">{r.url}</span>
              </span>
              {r.error && <div className="mt-0.5 pl-3.5 text-danger">{r.error}</div>}
            </td>
            <td className="py-1.5 pr-3">{r.via_proxy ? "Proxy" : t("diag.direct")}</td>
            <td className="py-1.5 text-right tabular-nums">{r.ms} ms</td>
          </tr>
        ))}
      </tbody>
    </table>
  );
}

export function Diagnostics() {
  const eff = usePolicy();
  const [info, setInfo] = useState<Info | null>(null);
  const [up, setUp] = useState<UpdateStatus | null>(null);
  useEffect(() => void updateApi.status().then((s) => s && setUp(s)).catch(() => {}), []);
  const [test, setTest] = useState<{ routes: Route[] } | null>(null);
  const [testing, setTesting] = useState(false);
  const [ticket, setTicket] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [busy, setBusy] = useState(false);
  const load = () => invoke<Info>("diag_info").then(setInfo).catch(() => {});
  useEffect(() => {
    load();
  }, []);

  const run = async (f: () => Promise<string>) => {
    setBusy(true);
    setMsg(null);
    try {
      setMsg({ ok: true, text: await f() });
    } catch (e) {
      setMsg({ ok: false, text: errorText(e) });
    } finally {
      setBusy(false);
    }
  };
  const verbose = !!info && info.verboseUntil * 1000 > Date.now();

  return (
    <div className="space-y-6">
      <section>
        <Line k={t("software.version")}>{info?.version ?? "…"}</Line>
        <Line k="Updates">
          <span className={up?.stale ? "text-warn" : ""}>{up ? `${updateLine(up)}${up.serial ? t("diag.index", { n: up.serial }) : ""}${up.phase && up.phase !== "idle" ? ` (${up.phase})` : ""}` : "…"}</span>
        </Line>
        <Line k="ID">{info?.id}</Line>
        <Line k={t("diag.system")}>{info?.os}</Line>
        <Line k={t("policy")}>
          {info ? `${t("policy.serial", { n: info.policy.serial })}${info.policy.group ? t("policy.group", { name: info.policy.group }) : ""} (${info.policy.sources.join(", ")})` : ""}
        </Line>
        <Line k="Server">{info?.relay}</Line>
        <Line k="Proxy">
          {info ? info.proxy ?? t("diag.noproxy") : ""}
          {proxyText(info?.proxyNotice) && <div className="mt-1 font-sans text-warn">{proxyText(info?.proxyNotice)}</div>}
        </Line>
        <Line k="DNS">{info ? (info.dns.error ? t("diag.failed", { error: info.dns.error }) : `${info.dns.addrs?.join(", ")} (${info.dns.ms} ms)`) : ""}</Line>
      </section>

      <section>
        <div className="flex items-center justify-between">
          <h3 className="text-callout font-semibold">{t("diag.routes")}</h3>
          <Button
            size="sm"
            disabled={testing}
            onClick={async () => {
              setTesting(true);
              setTest(await invoke<{ routes: Route[] }>("diag_test").catch(() => ({ routes: [] })));
              setTesting(false);
              load();
            }}
          >
            {testing ? t("diag.testing") : t("diag.test")}
          </Button>
        </div>
        <p className="mt-1 text-caption text-muted">{test ? t("diag.tested") : t("diag.recent")}</p>
        <div className="mt-2">
          <Routes routes={test?.routes ?? info?.routes ?? []} />
        </div>
      </section>

      {!!info?.errors.length && (
        <section>
          <h3 className="text-callout font-semibold">{t("diag.errors")}</h3>
          <pre className="mt-2 max-h-48 overflow-auto whitespace-pre-wrap rounded-xl bg-parchment p-3 font-mono text-footnote leading-5">{info.errors.join("\n")}</pre>
        </section>
      )}

      <section>
        {isOn(eff, "diagnostics.verbose-logging") && (
          <div className="flex items-center gap-6 border-b border-hairline py-4">
            <div className="flex-1">
              <div className="text-callout">{t("diag.verbose.h")}</div>
              <div className="mt-0.5 text-caption text-muted">
                {verbose ? t("diag.verbose.until", { time: new Date(info!.verboseUntil * 1000).toLocaleTimeString(locale) }) : ""}
                {t("diag.verbose.hint")}
              </div>
            </div>
            <Toggle label={t("diag.verbose")} checked={verbose} onChange={(on) => invoke<number>("diag_verbose", { on }).then(() => load()).catch((e) => setMsg({ ok: false, text: errorText(e) }))} />
          </div>
        )}
        <div className="flex flex-wrap gap-2 pt-4">
          <Button size="sm" variant="ghost" onClick={() => invoke("diag_open_logs").catch((e) => setMsg({ ok: false, text: errorText(e) }))}>
            {t("diag.logs")}
          </Button>
          <Button size="sm" disabled={busy} onClick={() => run(async () => t("diag.saved", { path: await invoke<string>("diag_export") }))}>
            {t("diag.export")}
          </Button>
        </div>
        {isOn(eff, "diagnostics.upload") && (
          <form
            className="mt-4 flex items-center gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              run(async () => {
                await invoke("diag_upload", { ticket });
                setTicket("");
                return t("diag.sent");
              });
            }}
          >
            <TextField
              value={ticket}
              onChange={(e) => setTicket(e.target.value.toUpperCase().replace(/[^A-Z0-9]/g, "").slice(0, 8))}
              placeholder={t("diag.ticket")}
              aria-label={t("diag.ticket.label")}
              spellCheck={false}
              className="!h-9 !w-40 shrink-0 font-mono tracking-[0.15em]"
            />
            <Button size="sm" variant="primary" type="submit" disabled={busy || ticket.length !== 8} className="shrink-0 whitespace-nowrap">
              {t("diag.send")}
            </Button>
          </form>
        )}
        {msg && <div className={`mt-3 break-words text-footnote ${msg.ok ? "text-ok" : "text-danger"}`}>{msg.text}</div>}
      </section>
    </div>
  );
}
