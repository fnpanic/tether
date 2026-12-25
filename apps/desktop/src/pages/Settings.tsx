import { createContext, useContext, useEffect, useMemo, useState } from "react";
import qrcode from "qrcode-generator";
import { Activity, Info, KeyRound, Lock, Monitor, Moon, Network, Palette, Shield, Sun, Video, X } from "lucide-react";
import { api, invoke, type Status } from "../lib/ipc";
import { practiceLine, type AgentAnswer } from "../lib/agent";
import { errorText, isHidden, isLocked, isOn, usePolicy } from "../lib/policy";
import { Diagnostics } from "./Diagnostics";
import { updateApi, updateLine, type UpdateStatus } from "../components/UpdateCard";
import { getThemePref, setThemePref, type ThemePref } from "../lib/theme";
import { Button, Fingerprint, IconButton, isMac, Modal, SELECTED, Segmented, TextField, Toggle, useToast } from "../components/ui";
import { useMode } from "../lib/mode";
import { setEnabled, useInvites } from "../lib/invite";
import { passwordStrength } from "../lib/security";
import { recordingsApi, retentionText, uploadText, type RecordingsState } from "../lib/recordings";

type Section = "security" | "access" | "recording" | "appearance" | "network" | "diagnostics" | "about";

const NAV: { id: Section; label: string; icon: typeof Shield }[] = [
  { id: "security", label: "Security", icon: Shield },
  { id: "access", label: "Unattended access", icon: KeyRound },
  { id: "recording", label: "Recording", icon: Video },
  { id: "appearance", label: "Appearance", icon: Palette },
  { id: "network", label: "Network", icon: Network },
  { id: "diagnostics", label: "Diagnostics", icon: Activity },
  { id: "about", label: "About", icon: Info },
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
  return status?.needs_admin ? <div data-testid="admin-hint" className="mt-1">Windows asks for an administrator when you change these settings.</div> : null;
}

function Managed() {
  return (
    <span className="mt-1 inline-flex items-center gap-1 text-footnote text-muted">
      <Lock size={12} /> Managed by your organisation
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
          <span className="font-semibold text-ink">End-to-end encryption is always on.</span> Every session is encrypted between the two devices. Connections
          that cannot be encrypted are refused, and the relay server cannot see your screen, keystrokes or files.
          <AdminHint status={status} />
        </div>
      </div>
      <Row title="How others get in" desc="Choose whether incoming sessions need you to click Accept, a password, or either." feature="security.approve-mode" busy={approveBusy}>
        <Segmented
          value={approve as "both" | "click" | "password"}
          onChange={setApprove}
          options={[
            { value: "both", label: "Either" },
            { value: "click", label: "Accept only" },
            { value: "password", label: "Password only" },
          ]}
        />
      </Row>
      <BoolOption k="enable-keyboard" f="permission.control" title="Allow control" desc="Remote users can use mouse and keyboard." />
      <BoolOption k="enable-clipboard" f="permission.clipboard" title="Allow clipboard" />
      <BoolOption k="enable-file-transfer" f="permission.file-transfer" title="Allow file transfer" />
      <BoolOption k="enable-audio" f="permission.audio" title={isMac ? "Microphone" : "Share audio"} desc={isMac ? "Remote users hear this Mac's microphone. The sound it plays is not sent." : undefined} />
      {!isMac && <BoolOption k="enable-block-input" f="permission.block-input" title="Allow blocking mouse and keyboard" desc="Remote users can block this PC's own mouse and keyboard during a session. Only where Tether is installed for unattended access. Ctrl+Alt+Del always works here." />}
      <InvitationLinks />
      <OwnFingerprint />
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
      title="Invitation links"
      desc="Optional. Adds “Invite customer” to the main window: a link that gives a customer TetherQS and shows you when they are ready. ID and one-time password work as before. Switching this off withdraws your open invitations."
      feature="connect.invitations"
    >
      <Toggle label="Invitation links" checked={on} disabled={busy} onChange={set} />
    </Row>
  );
}

function OwnFingerprint() {
  const [v, setV] = useState<string | null>(null);
  useEffect(() => {
    invoke<string>("device_fingerprint").then(setV, () => setV(""));
  }, []);
  return (
    <Row title="Fingerprint of this device" desc="To make sure a session really reaches this device, compare it with the one the other person sees under Statistics in their session toolbar.">
      <div className="text-footnote">{v ? <Fingerprint v={v} /> : v === "" && <span className="text-muted">Shown once this device has been Ready.</span>}</div>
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
        Unattended access lets you reach this device any time with a permanent password, without anyone in front of it.
        {status && !status.installed && " Installing Tether as a service also lets you reach the sign-in screen and administrator prompts."}
        <AdminHint status={status} />
      </div>
      {isOn(eff, "security.permanent-password") ? (
      <Row title="Permanent password" desc={st.hint} feature="security.permanent-password" busy={saving}>
        <form
          className="flex w-[280px] flex-col gap-2"
          onSubmit={async (e) => {
            e.preventDefault();
            setSaving(true);
            setMsg(null);
            try {
              await api.setPermanentPassword(pw);
              setMsg({ ok: true, text: "Password saved." });
              setPw("");
              setPw2("");
            } catch (err) {
              setMsg({ ok: false, text: errorText(err) });
            }
            setSaving(false);
          }}
        >
          <TextField type="password" autoComplete="new-password" value={pw} onChange={(e) => setPw(e.target.value)} placeholder="New password" aria-label="New password" className="!h-9" />
          <TextField
            type="password"
            autoComplete="new-password"
            value={pw2}
            onChange={(e) => setPw2(e.target.value)}
            placeholder="Repeat password"
            aria-label="Repeat password"
            aria-invalid={!!pw2 && !match}
            className={`!h-9 ${pw2 && !match ? "!border-danger" : ""}`}
          />
          <Button size="sm" variant="primary" type="submit" disabled={!st.ok || !match}>
            Set password
          </Button>
          {msg && <div className={`text-footnote ${msg.ok ? "text-ok" : "text-danger"}`}>{msg.text}</div>}
        </form>
      </Row>
      ) : (
        !isHidden(eff, "security.permanent-password") && (
          <Row title="Permanent password" desc="Your organisation does not allow a permanent password on this device.">
            <Managed />
          </Row>
        )
      )}
      <Row title="Accepted passwords" feature="security.verification-method" busy={verifyBusy}>
        <Segmented
          value={verify as "both" | "use-temporary-password" | "use-permanent-password"}
          onChange={setVerify}
          options={[
            { value: "both", label: "Both" },
            { value: "use-temporary-password", label: "One-time" },
            { value: "use-permanent-password", label: "Permanent" },
          ]}
        />
      </Row>
      <TwoFactor />
      {status && !status.installed && isOn(eff, "security.unattended") && (
        <Row title="Install as service" desc="Starts with the computer and stays reachable when nobody is logged in. Requires administrator rights." feature="security.unattended">
          <div className="flex flex-col items-end gap-1">
            {/* On success Tether restarts with the service; the call only returns on failure or cancel. */}
            <Button size="sm" onClick={() => { setSvcErr(null); api.installService().catch((e) => setSvcErr(errorText(e))); }}>
              Install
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
    <Row title="Two-factor authentication" desc="Incoming sessions also need a 6-digit code from an authenticator app." busy={busy}>
      {enabled ? (
        <div className="flex flex-col items-end gap-1">
          {ask ? (
            <div className="flex items-center gap-2">
              <span className="text-footnote text-muted">Turn off two-factor authentication?</span>
              <Button size="sm" variant="ghost" onClick={() => setAsk(false)}>
                Cancel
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
                Turn off
              </Button>
            </div>
          ) : (
            <Button size="sm" variant="danger" onClick={() => setAsk(true)}>
              Turn off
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
              Or enter the key <span className="select-all font-mono text-ink">{secret}</span>
            </div>
          )}
          <TextField
            inputMode="numeric"
            autoComplete="one-time-code"
            maxLength={6}
            value={code}
            onChange={(e) => setCode(e.target.value.replace(/[^0-9]/g, ""))}
            placeholder="6-digit code"
            aria-label="Authenticator code"
            className="!h-9 font-mono tracking-[0.3em]"
          />
          {err && <div className="text-footnote text-danger">{err}</div>}
          <div className="flex gap-2">
            <Button size="sm" type="button" onClick={() => setUri(null)}>
              Cancel
            </Button>
            <Button size="sm" variant="primary" type="submit" disabled={code.length !== 6}>
              Verify and turn on
            </Button>
          </div>
        </form>
      ) : (
        <div className="flex flex-col items-end gap-1">
          <Button size="sm" variant="secondary" disabled={enabled === null} onClick={() => api.tfaBegin().then((u) => (setErr(null), setUri(u)), (e) => setErr(errorText(e)))}>
            Set up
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
    <Row title="Home view" desc="Advanced shows all your hosts with search, tags, saved searches and sessions instead of the ID box and recent cards." feature="ui.advanced">
      <Segmented
        value={m.mode}
        onChange={(v) => m.set(v)}
        options={[
          { value: "simple", label: "Simple" },
          { value: "advanced", label: "Advanced" },
        ]}
      />
    </Row>
  );
}

function Appearance() {
  const [theme, setTheme] = useState<ThemePref>(getThemePref());
  return (
    <>
    <HomeView />
    <Row title="Theme">
      <div className="flex gap-2">
        {(
          [
            ["system", "System", Monitor],
            ["light", "Light", Sun],
            ["dark", "Dark", Moon],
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
        Tether uses your organisation's built-in server. Override it only if your administrator asked you to.
        {!allowed && (
          <div>
            <Managed />
          </div>
        )}
      </div>
      <div className="mt-4 space-y-3">
        {field("ID server", "server", "built-in")}
        {field("Relay server", "relay", "same as ID server")}
        {field("Public key", "key", "built-in")}
      </div>
      <div className="mt-4 flex justify-end gap-2">
        {draft && (
          <Button size="sm" variant="ghost" onClick={() => setDraft(null)}>
            Discard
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
          Apply
        </Button>
      </div>
    </>
  );
}

const MODE: Record<string, string> = {
  off: "Off. Your organisation does not allow recording sessions.",
  "on-request": "When you click the camera button in a session's toolbar.",
  always: "Every session, from the start.",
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
        Recordings are standard video files (WebM or MP4) saved on this computer; any video player opens them. The other person is always asked
        first and sees that the session is recorded. Your recordings are listed on the main window.
      </div>
      <div className="border-b border-hairline py-4">
        <div className="flex items-center gap-6">
          <div className="min-w-0 flex-1">
            <div className="text-callout">Recording folder</div>
            <div data-testid="recording-folder" className="mt-1 break-all font-mono text-caption text-ink-80">
              {st?.folder ?? "…"}
            </div>
            {st?.locked ? <Managed /> : st?.custom && <div className="mt-0.5 text-footnote text-muted">Chosen by you</div>}
          </div>
          <div className="flex shrink-0 gap-2">
            {st && !st.locked && st.custom && (
              <Button size="sm" variant="ghost" onClick={() => act(recordingsApi.resetFolder())}>
                Use default
              </Button>
            )}
            {st && !st.locked && (
              <Button size="sm" onClick={() => act(recordingsApi.pickFolder())}>
                Change…
              </Button>
            )}
            <Button size="sm" onClick={() => act(recordingsApi.openFolder())}>
              Open folder
            </Button>
          </div>
        </div>
        {err && <div className="mt-2 text-footnote text-danger">{err}</div>}
      </div>
      <Row title="Record" desc={MODE[v("recording.mode")] ?? v("recording.mode")} feature="recording.mode">
        {null}
      </Row>
      <Row title="Upload" desc={uploadText(v("recording.upload"), v("recording.upload-target"), v("recording.keep-local") !== "N")} feature="recording.upload">
        {null}
      </Row>
      <Row title="Keep recordings" desc={retentionText(v("recording.max-days"))} feature="recording.max-days">
        {null}
      </Row>
      <p className="mt-3 text-footnote text-muted">Recording mode, upload and retention are set by your organisation's policy.</p>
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
          Policy {eff.serial ? `serial ${eff.serial}` : "defaults"}
          {eff.group ? `, group ${eff.group}` : ""} · {eff.sources.join(", ")}
        </div>
      )}
      <div className="flex items-center gap-3">
        <Button
          size="sm"
          onClick={() => {
            setUp("Checking…");
            updateApi.check().then(setUp).catch((e) => setUp(errorText(e)));
          }}
        >
          Check for updates
        </Button>
        {up && <span className={typeof up !== "string" && up.stale ? "text-warn" : ""}>{typeof up === "string" ? up : updateLine(up)}</span>}
      </div>
      <p>Fast, private remote desktop. Built on the RustDesk open-source core.</p>
      <p>
        Licensed under the GNU Affero General Public License v3. You can get the complete source code of this build, including our changes:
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
          Source code: {status.source}
        </a>
      )}
      <details>
        <summary className="cursor-pointer text-accent">Third-party licences</summary>
        <iframe src="/third-party.html" sandbox="" loading="lazy" title="Third-party licences" className="mt-2 h-64 w-full rounded-lg border border-hairline" />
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
    <Modal label="Settings" onClose={onClose} width="min(860px,94vw)" className="flex h-[min(600px,92vh)] overflow-hidden rounded-2xl">
      <Notify.Provider value={toast.show}>
        <nav className="flex w-56 shrink-0 flex-col gap-0.5 border-r border-hairline bg-parchment p-3">
          <div className="px-3 pb-3 pt-2 text-callout font-semibold">Settings</div>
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
            <IconButton label="Close settings" onClick={onClose}>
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
