import { createContext, useContext, useEffect, useMemo, useState } from "react";
import qrcode from "qrcode-generator";
import { Activity, Info, KeyRound, Lock, Monitor, Moon, Network, Palette, Shield, Sun, Video, X } from "lucide-react";
import { api, invoke, type Status } from "../lib/ipc";
import { practiceLine, type AgentAnswer } from "../lib/agent";
import { lang, t } from "../lib/lang";
import { errorText, isHidden, isLocked, isOn, usePolicy } from "../lib/policy";
import { Diagnostics } from "./Diagnostics";
import { updateApi, updateLine, type UpdateStatus } from "../components/UpdateCard";
import { getThemePref, setThemePref, type ThemePref } from "../lib/theme";
import { Button, Fingerprint, IconButton, isMac, Modal, SELECTED, Segmented, TextField, Toggle, useToast } from "../components/ui";
import { useMode } from "../lib/mode";
import type { Identity } from "../lib/hosts/store";
import { setEnabled, useInvites } from "../lib/invite";
import { passwordStrength } from "../lib/security";
import { recordingsApi, retentionText, uploadText, type RecordingsState } from "../lib/recordings";

type Section = "security" | "access" | "recording" | "appearance" | "network" | "diagnostics" | "about";

const NAV: { id: Section; label: string; icon: typeof Shield }[] = [
  { id: "security", label: t("set.security"), icon: Shield },
  { id: "access", label: t("set.access"), icon: KeyRound },
  { id: "recording", label: t("set.recording"), icon: Video },
  { id: "appearance", label: t("set.appearance"), icon: Palette },
  { id: "network", label: t("set.network"), icon: Network },
  { id: "diagnostics", label: t("set.diagnostics"), icon: Activity },
  { id: "about", label: t("set.about"), icon: Info },
];

/** The Settings dialog's toast, for the option controls inside it. */
const Notify = createContext<(m: string) => void>(() => {});

function useOption(key: string, def = "") {
  const [v, setV] = useState(def);
  // Windows may be asking for an administrator.
  const [busy, setBusy] = useState(false);
  const notify = useContext(Notify);
  useEffect(() => {
    api.getOption(key).then((x) => setV(x || def)).catch(() => {});
  }, [key, def]);
  const set = (nv: string) => {
    if (nv === v) return;
    setV(nv);
    setBusy(true);
    // Refused (policy, disk) or not confirmed: say why and show the value that is in force.
    api.setOption(key, nv === def ? "" : nv).catch((e) => {
      notify(errorText(e));
      return api.getOption(key).then((x) => setV(x || def)).catch(() => {});
    }).finally(() => setBusy(false));
  };
  return [v, set, busy] as const;
}

/** Only where Windows will ask: the service protects these settings from standard users. */
function AdminHint({ status }: { status: Status | null }) {
  return status?.needs_admin ? <div data-testid="admin-hint" className="mt-1">{t("set.admin")}</div> : null;
}

function Managed() {
  return (
    <span className="mt-1 inline-flex items-center gap-1 text-footnote text-muted">
      <Lock size={12} /> {t("set.managed")}
    </span>
  );
}

/** Policy feature gate: hidden features are not rendered, locked ones are disabled with a badge. */
function Row({ title, desc, feature, busy, children }: { title: string; desc?: string; feature?: string; busy?: boolean; children: React.ReactNode }) {
  const eff = usePolicy();
  if (feature && isHidden(eff, feature)) return null;
  const locked = !!feature && isLocked(eff, feature);
  return (
    <div className="flex items-center gap-6 border-b border-hairline py-4 last:border-0">
      <div className="min-w-0 flex-1">
        <div className="text-callout">{title}</div>
        {desc && <div className="mt-0.5 text-caption leading-relaxed text-muted">{desc}</div>}
        {locked && <Managed />}
      </div>
      <fieldset disabled={locked || busy} aria-busy={busy} className={`min-w-0 ${locked || busy ? "opacity-60" : ""}`}>
        {children}
      </fieldset>
    </div>
  );
}

function BoolOption({ k, f, title, desc }: { k: string; f: string; title: string; desc?: string }) {
  // Core options use "N" to disable and empty for the default (enabled).
  const [v, set, busy] = useOption(k, "Y");
  return (
    <Row title={title} desc={desc} feature={f} busy={busy}>
      <Toggle label={title} checked={v !== "N"} onChange={(on) => set(on ? "Y" : "N")} />
    </Row>
  );
}

function Security({ status }: { status: Status | null }) {
  const [approve, setApprove, approveBusy] = useOption("approve-mode", "both");
  return (
    <>
      <div className="flex items-start gap-3 rounded-2xl bg-parchment p-4">
        <Lock size={16} className="mt-0.5 shrink-0 text-ok" />
        <div className="text-caption text-muted">
          <span className="font-semibold text-ink">{t("set.e2e")}</span> {t("set.e2e.text")}
          <AdminHint status={status} />
        </div>
      </div>
      <Row title={t("set.approve")} desc={t("set.approve.hint")} feature="security.approve-mode" busy={approveBusy}>
        <Segmented
          value={approve as "both" | "click" | "password"}
          onChange={setApprove}
          options={[
            { value: "both", label: t("set.approve.both") },
            { value: "click", label: t("set.approve.click") },
            { value: "password", label: t("set.approve.password") },
          ]}
        />
      </Row>
      <BoolOption k="enable-keyboard" f="permission.control" title={t("set.control")} desc={t("set.control.hint")} />
      <BoolOption k="enable-clipboard" f="permission.clipboard" title={t("set.clipboard")} />
      <BoolOption k="enable-file-transfer" f="permission.file-transfer" title={t("set.files")} />
      <BoolOption k="enable-audio" f="permission.audio" title={isMac ? t("perm.microphone") : t("set.audio")} desc={isMac ? t("set.mic.hint") : undefined} />
      {!isMac && <BoolOption k="enable-block-input" f="permission.block-input" title={t("set.block")} desc={t("set.block.hint")} />}
      <InvitationLinks />
      <OwnFingerprint />
      <OwnArea />
      <HealthAgentLine />
    </>
  );
}

function InvitationLinks() {
  const on = useInvites((s) => s.on);
  const [busy, setBusy] = useState(false);
  const say = useContext(Notify);
  const set = (v: boolean) => {
    setBusy(true);
    setEnabled(v)
      .then((left) => left && say(left), (e) => say(errorText(e)))
      .finally(() => setBusy(false));
  };
  return (
    <Row
      title={t("set.invite")}
      desc={t("set.invite.hint")}
      feature="connect.invitations"
    >
      <Toggle label={t("set.invite")} checked={on} disabled={busy} onChange={set} />
    </Row>
  );
}

function OwnFingerprint() {
  const [v, setV] = useState<string | null>(null);
  useEffect(() => {
    invoke<string>("device_fingerprint").then(setV, () => setV(""));
  }, []);
  return (
    <Row title={t("set.fingerprint")} desc={t("set.fingerprint.hint")}>
      <div className="text-footnote">{v ? <Fingerprint v={v} /> : v === "" && <span className="text-muted">{t("set.fingerprint.none")}</span>}</div>
    </Row>
  );
}

/** Where the organisation's access list lets this app connect to. Nothing without such a list. */
function OwnArea() {
  const [v, setV] = useState<Identity | null>(null);
  useEffect(() => {
    invoke<Identity>("team_identity").then(setV, () => {});
  }, []);
  if (!v?.access) return null;
  const { org, scope } = v.access;
  const where = !scope ? t("set.area.unlisted", { fp: v.fingerprint }) : scope.includes("*") ? t("set.area.all") : scope.length ? t("set.area.groups", { groups: scope.join(", ") }) : t("set.area.none");
  return (
    <Row title={t("set.area")} desc={t("set.area.hint", { org })}>
      <div data-testid="own-area" className={`max-w-[280px] break-words text-right text-footnote ${scope?.length ? "" : "text-warn"}`}>
        {where}
      </div>
    </Row>
  );
}

/** Spec 7.3: read-only, only when Tether installed the health monitoring agent on this computer
 *  (the practice removes it the Windows way). Nothing when the backend has no answer. */
function HealthAgentLine() {
  const [a, setA] = useState<AgentAnswer | null>(null);
  useEffect(() => {
    invoke<AgentAnswer>("health_agent_status").then(setA, () => {});
  }, []);
  const line = practiceLine(a);
  return line ? (
    <div data-testid="health-agent-line" className="border-b border-hairline py-4 text-caption leading-relaxed text-muted last:border-0">
      {line}
    </div>
  ) : null;
}

function Access({ status }: { status: Status | null }) {
  const [pw, setPw] = useState("");
  const [pw2, setPw2] = useState("");
  const [msg, setMsg] = useState<{ ok: boolean; text: string } | null>(null);
  const [svcErr, setSvcErr] = useState<string | null>(null);
  const [verify, setVerify, verifyBusy] = useOption("verification-method", "both");
  const [saving, setSaving] = useState(false);
  const eff = usePolicy();
  const st = passwordStrength(pw);
  const match = pw === pw2;
  return (
    <>
      <div className="rounded-2xl bg-parchment p-4 text-caption text-muted">
        {t("set.access.text")}
        {status && !status.installed && t("set.access.service")}
        <AdminHint status={status} />
      </div>
      {isOn(eff, "security.permanent-password") ? (
      <Row title={t("set.pw")} desc={st.hint} feature="security.permanent-password" busy={saving}>
        <form
          className="flex w-[280px] flex-col gap-2"
          onSubmit={async (e) => {
            e.preventDefault();
            setSaving(true);
            setMsg(null);
            try {
              await api.setPermanentPassword(pw);
              setMsg({ ok: true, text: t("set.pw.saved") });
              setPw("");
              setPw2("");
            } catch (err) {
              setMsg({ ok: false, text: errorText(err) });
            }
            setSaving(false);
          }}
        >
          <TextField type="password" autoComplete="new-password" value={pw} onChange={(e) => setPw(e.target.value)} placeholder={t("home.password.new")} aria-label={t("home.password.new")} className="!h-9" />
          <TextField
            type="password"
            autoComplete="new-password"
            value={pw2}
            onChange={(e) => setPw2(e.target.value)}
            placeholder={t("set.pw.repeat")}
            aria-label={t("set.pw.repeat")}
            aria-invalid={!!pw2 && !match}
            className={`!h-9 ${pw2 && !match ? "!border-danger" : ""}`}
          />
          <Button size="sm" variant="primary" type="submit" disabled={!st.ok || !match}>
            {t("set.pw.set")}
          </Button>
          {msg && <div className={`text-footnote ${msg.ok ? "text-ok" : "text-danger"}`}>{msg.text}</div>}
        </form>
      </Row>
      ) : (
        !isHidden(eff, "security.permanent-password") && (
          <Row title={t("set.pw")} desc={t("set.pw.off")}>
            <Managed />
          </Row>
        )
      )}
      <Row title={t("set.verify")} feature="security.verification-method" busy={verifyBusy}>
        <Segmented
          value={verify as "both" | "use-temporary-password" | "use-permanent-password"}
          onChange={setVerify}
          options={[
            { value: "both", label: t("set.verify.both") },
            { value: "use-temporary-password", label: t("set.verify.once") },
            { value: "use-permanent-password", label: t("set.verify.permanent") },
          ]}
        />
      </Row>
      <TwoFactor />
      {status && !status.installed && isOn(eff, "security.unattended") && (
        <Row title={t("set.service")} desc={t("set.service.hint")} feature="security.unattended">
          <div className="flex flex-col items-end gap-1">
            {/* On success Tether restarts with the service; the call only returns on failure or cancel. */}
            <Button size="sm" onClick={() => { setSvcErr(null); api.installService().catch((e) => setSvcErr(errorText(e))); }}>
              {t("agent.ask.install.do")}
            </Button>
            {svcErr && <div className="text-footnote text-danger">{svcErr}</div>}
          </div>
        </Row>
      )}
    </>
  );
}

function Qr({ text, size = 168 }: { text: string; size?: number }) {
  const svg = useMemo(() => {
    const q = qrcode(0, "M");
    q.addData(text);
    q.make();
    return q.createSvgTag({ cellSize: 4, margin: 2, scalable: true });
  }, [text]);
  // SVG is generated locally from our own otpauth URI, not from untrusted input.
  return <div style={{ width: size, height: size }} className="overflow-hidden rounded-md bg-white p-1" dangerouslySetInnerHTML={{ __html: svg }} />;
}

function TwoFactor() {
  const [enabled, setEnabled] = useState<boolean | null>(null);
  const [uri, setUri] = useState<string | null>(null);
  const [code, setCode] = useState("");
  const [err, setErr] = useState<string | null>(null);
  const [ask, setAsk] = useState(false);
  const [busy, setBusy] = useState(false);
  const load = () => api.tfaEnabled().then(setEnabled).catch(() => setEnabled(false));
  useEffect(() => {
    load();
  }, []);
  const failed = (e: unknown) => {
    setErr(errorText(e));
    return load();
  };
  const secret = uri ? new URLSearchParams(uri.split("?")[1] ?? "").get("secret") : null;
  return (
    <Row title={t("set.2fa")} desc={t("set.2fa.hint")} busy={busy}>
      {enabled ? (
        <div className="flex flex-col items-end gap-1">
          {ask ? (
            <div className="flex items-center gap-2">
              <span className="text-footnote text-muted">{t("set.2fa.ask")}</span>
              <Button size="sm" variant="ghost" onClick={() => setAsk(false)}>
                {t("cancel")}
              </Button>
              <Button
                size="sm"
                variant="danger"
                onClick={() => {
                  setAsk(false);
                  setBusy(true);
                  api.tfaDisable().then(() => (setEnabled(false), setErr(null)), failed).finally(() => setBusy(false));
                }}
              >
                {t("turnoff")}
              </Button>
            </div>
          ) : (
            <Button size="sm" variant="danger" onClick={() => setAsk(true)}>
              {t("turnoff")}
            </Button>
          )}
          {err && <div className="text-footnote text-danger">{err}</div>}
        </div>
      ) : uri ? (
        <form
          className="flex w-[280px] flex-col items-start gap-3"
          onSubmit={async (e) => {
            e.preventDefault();
            setBusy(true);
            try {
              await api.tfaConfirm(code);
              setEnabled(true);
              setUri(null);
              setErr(null);
            } catch (x) {
              await failed(x);
            }
            setBusy(false);
          }}
        >
          <Qr text={uri} />
          {secret && (
            <div className="text-footnote text-muted">
              {t("set.2fa.key")} <span className="select-all font-mono text-ink">{secret}</span>
            </div>
          )}
          <TextField
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={6}
            value={code}
            onChange={(e) => setCode(e.target.value.replace(/[^0-9]/g, ""))}
            placeholder={t("set.2fa.code")}
            aria-label={t("set.2fa.code.label")}
            className="!h-9 font-mono tracking-[0.3em]"
          />
          {err && <div className="text-footnote text-danger">{err}</div>}
          <div className="flex gap-2">
            <Button size="sm" type="button" onClick={() => setUri(null)}>
              {t("cancel")}
            </Button>
            <Button size="sm" variant="primary" type="submit" disabled={code.length !== 6}>
              {t("set.2fa.on")}
            </Button>
          </div>
        </form>
      ) : (
        <div className="flex flex-col items-end gap-1">
          <Button size="sm" variant="secondary" disabled={enabled === null} onClick={() => api.tfaBegin().then((u) => (setErr(null), setUri(u)), (e) => setErr(errorText(e)))}>
            {t("set.2fa.setup")}
          </Button>
          {err && <div className="text-footnote text-danger">{err}</div>}
        </div>
      )}
    </Row>
  );
}

function HomeView() {
  const m = useMode();
  if (m.policy === "off") return null;
  return (
    <Row title={t("set.home")} desc={t("set.home.hint")} feature="ui.advanced">
      <Segmented
        value={m.mode}
        onChange={(v) => m.set(v)}
        options={[
          { value: "simple", label: t("set.home.simple") },
          { value: "advanced", label: t("set.home.advanced") },
        ]}
      />
    </Row>
  );
}

function Appearance() {
  const [theme, setTheme] = useState<ThemePref>(getThemePref());
  const [language, setLanguage] = useState<"" | "de" | "en" | null>(null);
  const toast = useToast();
  useEffect(() => void invoke<"" | "de" | "en">("language").then(setLanguage, () => {}), []);
  const chooseLanguage = (v: "" | "de" | "en") =>
    void invoke<boolean>("set_language", { language: v }).then(
      (german) => {
        setLanguage(v);
        if (german === (lang === "de")) return;
        // The texts are read once at start.
        location.hash = german ? "/?lang=de" : "/";
        location.reload();
      },
      (e) => toast.show(errorText(e)),
    );
  return (
    <>
    <HomeView />
    <Row title={t("set.theme")}>
      <div className="flex gap-2">
        {(
          [
            ["system", t("set.system"), Monitor],
            ["light", t("set.theme.light"), Sun],
            ["dark", t("set.theme.dark"), Moon],
          ] as const
        ).map(([v, label, Icon]) => (
          <button
            key={v}
            onClick={() => {
              setTheme(v);
              setThemePref(v);
            }}
            className={`flex w-24 flex-col items-center gap-2 rounded-xl border p-3 text-caption transition ${theme === v ? "border-accent text-ink" : "border-hairline text-muted hover:text-ink"}`}
          >
            <Icon size={18} />
            {label}
          </button>
        ))}
      </div>
    </Row>
    <Row title={t("set.lang")} desc={t("set.lang.hint")}>
      {language !== null && (
        <Segmented
          value={language}
          onChange={chooseLanguage}
          options={[
            { value: "", label: t("set.system") },
            { value: "de", label: "Deutsch" },
            { value: "en", label: "English" },
          ]}
        />
      )}
    </Row>
    {toast.node}
    </>
  );
}

function NetworkSection() {
  const [server, setServer] = useOption("custom-rendezvous-server");
  const [relay, setRelay] = useOption("relay-server");
  const [key, setKey] = useOption("key");
  const [draft, setDraft] = useState<{ server: string; relay: string; key: string } | null>(null);
  const eff = usePolicy();
  const allowed = isOn(eff, "settings.server", false);
  const d = draft ?? { server, relay, key };
  const field = (label: string, k: keyof typeof d, ph: string) => (
    <label className="block">
      <span className="text-caption text-muted">{label}</span>
      <input
        value={d[k]}
        disabled={!allowed}
        spellCheck={false}
        onChange={(e) => setDraft({ ...d, [k]: e.target.value })}
        placeholder={ph}
        className="mt-1 h-9 w-full rounded-xl border border-hairline bg-parchment px-3.5 font-mono text-caption outline-none focus-visible:border-focus"
      />
    </label>
  );
  return (
    <>
      <div className="rounded-2xl bg-parchment p-4 text-caption leading-relaxed text-muted">
        {t("set.server")}
        {!allowed && (
          <div>
            <Managed />
          </div>
        )}
      </div>
      <div className="mt-4 space-y-3">
        {field(t("set.server.id"), "server", t("set.server.builtin"))}
        {field(t("set.server.relay"), "relay", t("set.server.same"))}
        {field(t("set.server.key"), "key", t("set.server.builtin"))}
      </div>
      <div className="mt-4 flex justify-end gap-2">
        {draft && (
          <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>
            {t("discard")}
          </Button>
        )}
        <Button
          size="sm"
          variant="primary"
          disabled={!draft || !allowed}
          onClick={() => {
            setServer(d.server.trim());
            setRelay(d.relay.trim());
            setKey(d.key.trim());
            setDraft(null);
          }}
        >
          {t("apply")}
        </Button>
      </div>
    </>
  );
}

const MODE: Record<string, string> = {
  off: t("set.rec.off"),
  "on-request": t("set.rec.request"),
  always: t("set.rec.always"),
};

function RecordingSection() {
  const eff = usePolicy();
  const [st, setSt] = useState<RecordingsState | null>(null);
  const [err, setErr] = useState<string | null>(null);
  const load = () => recordingsApi.list().then(setSt).catch((e) => setErr(errorText(e)));
  useEffect(() => {
    load();
  }, []);
  const act = (p: Promise<unknown>) => p.then(load).catch((e) => setErr(errorText(e)));
  const v = (k: string) => eff?.values[k] ?? "";
  return (
    <>
      <div className="rounded-2xl bg-parchment p-4 text-caption leading-relaxed text-muted">
        {t("set.rec.text")}
      </div>
      <div className="border-b border-hairline py-4">
        <div className="flex items-center gap-6">
          <div className="min-w-0 flex-1">
            <div className="text-callout">{t("set.rec.folder")}</div>
            <div data-testid="recording-folder" className="mt-1 break-all font-mono text-caption text-ink-80">
              {st?.folder ?? "…"}
            </div>
            {st?.locked ? <Managed /> : st?.custom && <div className="mt-0.5 text-footnote text-muted">{t("set.rec.custom")}</div>}
          </div>
          <div className="flex shrink-0 gap-2">
            {st && !st.locked && st.custom && (
              <Button size="sm" variant="ghost" onClick={() => act(recordingsApi.resetFolder())}>
                {t("set.rec.default")}
              </Button>
            )}
            {st && !st.locked && (
              <Button size="sm" onClick={() => act(recordingsApi.pickFolder())}>
                {t("set.rec.change")}
              </Button>
            )}
            <Button size="sm" onClick={() => act(recordingsApi.openFolder())}>
              {t("folder.open")}
            </Button>
          </div>
        </div>
        {err && <div className="mt-2 text-footnote text-danger">{err}</div>}
      </div>
      <Row title={t("set.rec.when")} desc={MODE[v("recording.mode")] ?? v("recording.mode")} feature="recording.mode">
        {null}
      </Row>
      <Row title={t("ft.upload")} desc={uploadText(v("recording.upload"), v("recording.upload-target"), v("recording.keep-local") !== "N")} feature="recording.upload">
        {null}
      </Row>
      <Row title={t("set.rec.keep")} desc={retentionText(v("recording.max-days"))} feature="recording.max-days">
        {null}
      </Row>
      <p className="mt-3 text-footnote text-muted">{t("set.rec.policy")}</p>
    </>
  );
}

function About({ status }: { status: Status | null }) {
  const eff = usePolicy();
  const [up, setUp] = useState<UpdateStatus | string | null>(null);
  return (
    <div className="space-y-3 text-caption leading-relaxed text-muted">
      <div>
        <span className="text-ink">Tether</span> {status?.version ?? ""}
      </div>
      {eff && (
        <div>
          {t("policy")} {eff.serial ? t("policy.serial", { n: eff.serial }) : t("policy.defaults")}
          {eff.group ? t("policy.group", { name: eff.group }) : ""} · {eff.sources.join(", ")}
        </div>
      )}
      <div className="flex items-center gap-3">
        <Button
          size="sm"
          onClick={() => {
            setUp(t("set.checking"));
            updateApi.check().then(setUp).catch((e) => setUp(errorText(e)));
          }}
        >
          {t("set.check")}
        </Button>
        {up && <span className={typeof up !== "string" && up.stale ? "text-warn" : ""}>{typeof up === "string" ? up : updateLine(up)}</span>}
      </div>
      <p>{t("set.about.text")}</p>
      <p>
        {t("set.license")}
      </p>
      {status && (
        <a
          href={status.source}
          className="break-all text-accent"
          onClick={(e) => {
            e.preventDefault();
            invoke("source_open").catch(() => {});
          }}
        >
          {t("set.source", { url: status.source })}
        </a>
      )}
      <details>
        <summary className="cursor-pointer text-accent">{t("set.licenses")}</summary>
        <iframe src="/third-party.html" sandbox="" loading="lazy" title={t("set.licenses")} className="mt-2 h-64 w-full rounded-lg border border-hairline" />
      </details>
    </div>
  );
}

export function Settings({ onClose, status }: { onClose: () => void; status: Status | null }) {
  const [sec, setSec] = useState<Section>("security");
  const eff = usePolicy();
  const nav = NAV.filter((n) => n.id !== "diagnostics" || isOn(eff, "diagnostics.page"));
  const toast = useToast();
  return (
    <Modal label={t("settings")} onClose={onClose} width="min(860px,94vw)" className="flex h-[min(600px,92vh)] overflow-hidden rounded-2xl">
      <Notify.Provider value={toast.show}>
        <nav className="flex w-56 shrink-0 flex-col gap-0.5 border-r border-hairline bg-parchment p-3">
          <div className="px-3 pb-3 pt-2 text-callout font-semibold">{t("settings")}</div>
          {nav.map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              onClick={() => setSec(id)}
              aria-current={sec === id || undefined}
              className={`flex items-center gap-2.5 h-9 rounded-md px-3 text-left text-caption transition ${sec === id ? SELECTED : "text-muted hover:bg-tile-2 hover:text-ink"}`}
            >
              <Icon size={16} />
              {label}
            </button>
          ))}
        </nav>
        <div className="flex min-w-0 flex-1 flex-col">
          <div className="flex items-center justify-between px-7 pb-2 pt-5">
            <h2 className="text-title font-semibold">{NAV.find((n) => n.id === sec)!.label}</h2>
            <IconButton label={t("set.close")} onClick={onClose}>
              <X size={18} />
            </IconButton>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto px-7 pb-7">
            {sec === "security" && <Security status={status} />}
            {sec === "access" && <Access status={status} />}
            {sec === "recording" && <RecordingSection />}
            {sec === "appearance" && <Appearance />}
            {sec === "network" && <NetworkSection />}
            {sec === "diagnostics" && <Diagnostics />}
            {sec === "about" && <About status={status} />}
          </div>
        </div>
        {toast.node}
      </Notify.Provider>
    </Modal>
  );
}
