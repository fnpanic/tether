// Tether Manage as a service in a browser: sign-in, account set-up, and what lies around the app
// there (the service's warning, a sign-in on top when the session ended). lib/web-shell.ts.
import { useEffect, useState, useSyncExternalStore } from "react";
import qrcode from "qrcode-generator";
import { App } from "../App";
import { current, enrolBegin, enrolFinish, invoke, refresh, signIn, start, watch } from "../lib/web-shell";
import { Button, Card, CopyButton, CopyField, ErrorText, Label, Modal, TextField } from "../components/ui";

const MIN_PASSWORD = 14;

/** A page with one card, as the exe's unlock window; scrolls when the window is short. */
function Page({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div className="h-full overflow-auto bg-parchment">
      <main className="grid min-h-full place-items-center p-8">
        <Card className="animate-rise w-[440px] max-w-full p-8!">
          <h1 className="text-title font-semibold">{title}</h1>
          {children}
        </Card>
      </main>
    </div>
  );
}

function Fingerprint({ value }: { value: string }) {
  return (
    <>
      <p className="my-4 select-text rounded-xl bg-parchment p-4 text-center font-mono text-headline font-semibold" aria-label="Fingerprint of your key">
        {value}
      </p>
      <p className="text-caption text-muted">
        Read this fingerprint to a key holder, by phone or in person. They compare it, give your account its roles on the Team page of Tether Manage on their PC, and publish. Until then you cannot sign in.
      </p>
    </>
  );
}

function SignInForm() {
  const [name, setName] = useState("");
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<string | null>(null);
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    setBusy(true);
    setError(null);
    setPending(null);
    try {
      await signIn(name.trim(), password, code.replace(/\s+/g, ""));
    } catch (e: any) {
      setError(e.message);
      setPending(e.status === 403 ? (e.key ?? null) : null);
      // Each code works once.
      setCode("");
    } finally {
      setBusy(false);
    }
  };
  return (
    <form onSubmit={submit} className="mt-6 flex flex-col gap-4">
      <Label text="Name">
        <TextField autoFocus data-autofocus autoComplete="username" autoCapitalize="none" spellCheck={false} value={name} onChange={(e) => setName(e.target.value)} />
      </Label>
      <Label text="Password">
        <TextField type="password" autoComplete="current-password" value={password} onChange={(e) => setPassword(e.target.value)} />
      </Label>
      <Label text="Code" hint="The 6 digits your authenticator app shows now.">
        <TextField inputMode="numeric" autoComplete="one-time-code" value={code} onChange={(e) => setCode(e.target.value)} />
      </Label>
      <ErrorText error={error} />
      {pending && <Fingerprint value={pending} />}
      <Button variant="primary" size="lg" disabled={busy || !name.trim() || !password || !code.trim()}>
        {busy ? "Signing in…" : "Sign in"}
      </Button>
      <p className="text-footnote text-muted">This site never asks for the passphrase of the signing keys or for a key file. If a page here does, enter nothing and tell your administrator.</p>
    </form>
  );
}

/** Drawn as elements, not as markup: the service's page takes no inline styles or scripts. */
function Qr({ text }: { text: string }) {
  const q = qrcode(0, "M");
  q.addData(text);
  q.make();
  const n = q.getModuleCount();
  let d = "";
  for (let y = 0; y < n; y++) for (let x = 0; x < n; x++) if (q.isDark(y, x)) d += `M${x} ${y}h1v1h-1z`;
  return (
    <svg role="img" aria-label="QR code for your authenticator app" viewBox={`-4 -4 ${n + 8} ${n + 8}`} width={184} height={184} shapeRendering="crispEdges" className="shrink-0 self-center rounded-md bg-white">
      <path d={d} fill="#000" />
    </svg>
  );
}

function Enrol() {
  const [token] = useState(() => location.hash.slice(1));
  const [account, setAccount] = useState<{ name: string; secret: string; otpauth: string } | null>(null);
  const [password, setPassword] = useState("");
  const [again, setAgain] = useState("");
  const [code, setCode] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState<{ name: string; key: string; fingerprint: string } | null>(null);
  useEffect(() => {
    if (token) enrolBegin(token).then(setAccount, (e) => setError(e.message));
    else setError("This address is not complete. Open the whole link you were given.");
    // A second link opened in the same tab changes only the part after the #.
    const reload = () => location.reload();
    addEventListener("hashchange", reload);
    return () => removeEventListener("hashchange", reload);
  }, []);

  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if ([...password].length < MIN_PASSWORD) return setError(`The password needs at least ${MIN_PASSWORD} characters.`);
    if (password !== again) return setError("The passwords do not match.");
    setBusy(true);
    setError(null);
    try {
      setDone(await enrolFinish(token, password, code.replace(/\s+/g, "")));
      // The link is used up: a reload goes to the sign-in.
      history.replaceState(null, "", "/");
    } catch (e: any) {
      setError(e.message);
      setCode("");
    } finally {
      setBusy(false);
    }
  };

  if (done)
    return (
      <Page title="Your account is ready to be approved">
        <Fingerprint value={done.fingerprint} />
        <div className="mt-6 flex flex-col gap-4">
          <Label text="Public key" hint={`For the key holder's Team page, with the name ${done.name}. It is not secret; send it by e-mail or chat.`}>
            <CopyField value={done.key} label="public key" />
          </Label>
          <Button size="lg" onClick={() => location.assign("/")}>
            Go to the sign-in
          </Button>
        </div>
      </Page>
    );
  if (!account)
    return (
      <Page title="Set up your account">
        <div className="mt-4 flex flex-col gap-3">{error ? <><ErrorText error={error} /><p className="text-caption text-muted">A link works once and for 24 hours. Ask your administrator for a new one if it is used up.</p></> : <p className="text-caption text-muted">Checking the link…</p>}</div>
      </Page>
    );
  return (
    <Page title="Set up your account">
      <p className="mt-2 text-callout text-muted">
        For <span className="font-semibold text-ink">{account.name}</span>. Choose a password and add the account to an authenticator app on your phone.
      </p>
      <form onSubmit={submit} className="mt-6 flex flex-col gap-4">
        <input type="text" autoComplete="username" readOnly hidden value={account.name} />
        <Label text="Password" hint={`At least ${MIN_PASSWORD} characters, for example a few random words. Nobody can read or recover it: if you forget it, you need a new link and a new approval.`}>
          <TextField autoFocus type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} />
        </Label>
        <Label text="Repeat password">
          <TextField type="password" autoComplete="new-password" value={again} onChange={(e) => setAgain(e.target.value)} />
        </Label>
        <div className="flex flex-col gap-2">
          <p className="text-caption font-semibold">Scan this with your authenticator app</p>
          <Qr text={account.otpauth} />
          <p className="text-footnote text-muted">Or type this secret into the app:</p>
          <div className="flex items-center gap-2 rounded-xl border border-hairline bg-parchment py-1 pl-3 pr-1">
            <code className="min-w-0 flex-1 select-text break-words font-mono text-caption">{account.secret.replace(/(.{4})(?=.)/g, "$1 ")}</code>
            <CopyButton text={account.secret} label="secret" />
          </div>
        </div>
        <Label text="Code" hint="The 6 digits the app shows for this account now.">
          <TextField inputMode="numeric" autoComplete="one-time-code" value={code} onChange={(e) => setCode(e.target.value)} />
        </Label>
        <ErrorText error={error} />
        <Button variant="primary" size="lg" disabled={busy || !password || !again || !code.trim()}>
          {busy ? "Working…" : "Set up the account"}
        </Button>
      </form>
    </Page>
  );
}

export function Service() {
  const [enrol] = useState(() => location.pathname === "/enrol");
  const s = useSyncExternalStore(watch, current);
  useEffect(() => (enrol ? undefined : start()), []);
  if (enrol) return <Enrol />;
  const { person } = s;
  if (!person)
    return s.ready ? (
      <Page title="Sign in to Tether Manage">
        <p className="mt-2 text-callout text-muted">With your account on this server.</p>
        <SignInForm />
        <p className="mt-4 text-footnote text-muted">Version {s.version}</p>
      </Page>
    ) : (
      s.error && (
        <Page title="Tether Manage">
          <div className="mt-4 flex flex-col items-start gap-4">
            <ErrorText error={s.error} />
            <Button onClick={() => void refresh()}>Try again</Button>
          </div>
        </Page>
      )
    );
  if (!person.roles.length)
    return (
      <Page title="No role">
        <p className="mt-2 text-callout text-muted">{person.name} has no Tether Manage role. A key holder assigns roles on the Team page of Tether Manage on their PC.</p>
        <Button className="mt-6" onClick={() => void invoke("signin_out").catch(() => refresh())}>
          Sign out
        </Button>
      </Page>
    );
  return (
    <div className="flex h-full flex-col">
      {s.warning && (
        <p role="alert" className="shrink-0 select-text border-b border-danger/50 px-6 py-2 text-caption text-danger">
          {s.warning}
        </p>
      )}
      {s.error && (
        <p role="alert" className="shrink-0 border-b border-danger/50 px-6 py-2 text-caption text-danger">
          {s.error}
        </p>
      )}
      {s.live && s.ending && (
        <p role="status" className="shrink-0 border-b border-hairline px-6 py-2 text-caption">
          {s.ending === "idle" ? "You will be signed out in about two minutes, because nobody uses this page. Move the mouse or press a key to stay signed in." : "You will have to sign in again in about two minutes: a sign-in does not last longer. What you typed stays."}
        </p>
      )}
      {s.waiting > 0 && (
        <p role="status" className="shrink-0 border-b border-hairline px-6 py-2 text-caption text-muted">
          The service is busy with the same request of somebody else. Trying again…
        </p>
      )}
      <div className="min-h-0 flex-1">
        {/* Somebody else gets a new page: nothing the person before left unsent may go out under their name. */}
        <App
          key={person.key}
          signin={{ offered: false, problem: null, busy: false, signed_in: true, name: person.name, key: person.key, manage: person.roles, note: null, alarm: null, relays: [] }}
        />
      </div>
      {!s.live && (
        <Modal width={440} title={<h2 className="text-headline font-semibold">Your session has ended</h2>}>
          <p className="text-callout text-muted">
            {s.why && <span className="select-text">{s.why} </span>}Sign in again as {person.name} to go on: what you typed is still here. If somebody else signs in, it is discarded.
          </p>
          <SignInForm />
        </Modal>
      )}
    </div>
  );
}
