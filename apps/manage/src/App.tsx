import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import { ask } from "@tauri-apps/plugin-dialog";
import { Activity, FileCode2, History, KeyRound, ListChecks, Lock, LogOut, Monitor, Package, Palette, ShieldCheck, Stethoscope, Unlock, Users } from "lucide-react";
import { api, emptyBundle, invoke, SERVICE, type AppState, type Bundle, type Change, type Live } from "./lib/ipc";
import { incomplete } from "./lib/live";
import { toRenew, type GrantsInfo } from "./lib/grants";
import type { TeamDoc } from "./lib/teamdoc";
import type { AccessDraft } from "./lib/access";
import { access, can, pageAllowed, ROLE_TEXT, type Access, type Action, type SignIn } from "./lib/roles";
import { Button, ErrorText, SELECTED, useToast } from "./components/ui";
import { PolicyBar, PolicyPublish } from "./components/policy-publish";
import { Gate } from "./pages/Gate";
import { Home } from "./pages/Home";
import { Policy } from "./pages/Policy";
import { Devices } from "./pages/Devices";
import { Sessions } from "./pages/Sessions";
import { Team } from "./pages/Team";
import { Releases } from "./pages/Releases";
import { DownloadPage } from "./pages/DownloadPage";
import { CustomApps } from "./pages/CustomApps";
import { Diagnostics } from "./pages/Diagnostics";
import { TeamActivity } from "./pages/TeamActivity";
import { Keys } from "./pages/Keys";

interface Ctx {
  state: AppState;
  reload: () => Promise<void>;
  draft: Bundle;
  /** `base`: when the content comes from elsewhere, what that was started from ("": not from a live policy). */
  setDraft: (b: Bundle, base?: string) => void;
  /** The hash of the live policy the draft was started from; "": not known. */
  draftBase: string;
  /** The draft has changes and was not started from what is live now: publishing it can undo a newer change. */
  draftStale: boolean;
  /** False until the draft is loaded: `draft` is then an empty placeholder nobody may edit or publish. */
  draftReady: boolean;
  /** Why the draft could not be loaded. */
  draftError: string | null;
  /** The last change is only in this window: it could not be saved. */
  saveError: string | null;
  /** The service: another tab loaded the draft since, so this one cannot save it (then with `saveError`). */
  draftElsewhere: boolean;
  /** Loads the saved draft again. */
  loadDraft: () => void;
  /** Start over from the live policy, or (`empty`) with nothing. */
  resetDraft: (empty?: boolean) => void;
  /** What the relays serve now; null while loading or when unreachable. */
  live: Live | null;
  /** Why the last live check failed (the relays' answers stay in `live`). */
  liveError: string | null;
  reloadLive: () => Promise<void>;
  /** Draft compared with the live policy. */
  changes: Change[];
  /** Draft compared with each other policy the relays serve with the same serial (Live.split). */
  split: { server: string; changes: Change[] }[];
  /** The live policies `changes` and `split` were compared with; the first is the one of `changes`. */
  comparedWith: Bundle[];
  dirty: boolean;
  /** Why the draft cannot be published, if it cannot. */
  invalid: string | null;
  /** Opens the publish review sheet. */
  publish: () => void;
  toast: (m: string) => void;
  go: (p: PageId) => void;
  /** Unpublished changes to the team document: kept while another page is open (Team page). */
  teamDraft: TeamDraft | null;
  setTeamDraft: React.Dispatch<React.SetStateAction<TeamDraft | null>>;
  /** The access list being edited (same page), and the hash of the live one it was started from; null: unchanged. */
  accessDraft: { doc: AccessDraft; base: string } | null;
  setAccessDraft: React.Dispatch<React.SetStateAction<Ctx["accessDraft"]>>;
  /** `teamDraft` differs from what the relays served, as far as the Team page knows. */
  teamEdited: React.RefObject<boolean>;
  /** The keys on this PC and the sign-in's Tether Manage roles. */
  access: Access;
  can: (x: Action) => boolean;
  /** The proposal a key holder loaded into the policy draft (removed from the relays once published). */
  reviewing: Proposal | null;
  setReviewing: (p: Proposal | null) => void;
}

/** The team document being edited, and the hash of the live one it was started from. */
interface TeamDraft {
  doc: TeamDoc;
  base: string;
  /** `doc` as it was last proposed. */
  proposed?: TeamDoc;
}

/** A proposal as proposals_list merges it over the relays. */
export interface Proposal {
  kind: "policy" | "team" | "release";
  author: { key_fingerprint: string; name: string; oid?: string; upn?: string };
  created: number;
  note: string;
  serial?: number;
  /** The hash of the live document it was started from; "": not known. */
  base: string;
  doc: any;
  ids: Record<string, string>;
  relays: string[];
  /** Relays that serve something else now than what it was based on. */
  stale: string[];
  /** The relay cannot read its file: it can only be removed (useProposals fills in the rest). */
  unreadable?: boolean;
}
const AppCtx = createContext<Ctx>(null!);
export const useApp = () => useContext(AppCtx);

const PAGES = [
  { id: "home", label: "Status and relays", icon: Activity, el: Home },
  { id: "policy", label: "Policy", icon: ShieldCheck, el: Policy },
  { id: "devices", label: "Devices", icon: Monitor, el: Devices },
  { id: "sessions", label: "Sessions", icon: History, el: Sessions },
  { id: "activity", label: "Team activity", icon: ListChecks, el: TeamActivity },
  { id: "team", label: "Team", icon: Users, el: Team },
  { id: "releases", label: "Releases", icon: Package, el: Releases },
  ...(SERVICE ? [] : ([{ id: "page", label: "Download page", icon: FileCode2, el: DownloadPage }, { id: "custom", label: "Custom apps", icon: Palette, el: CustomApps }] as const)),
  { id: "diag", label: "Diagnostics", icon: Stethoscope, el: Diagnostics },
  ...(SERVICE ? [] : ([{ id: "keys", label: "Keys", icon: KeyRound, el: Keys }] as const)),
] as const;
export type PageId = (typeof PAGES)[number]["id"];

/** `signin`: who is signed in at the service (pages/Service.tsx); the exe's own state says it otherwise. */
export function App({ signin }: { signin?: SignIn }) {
  const [own, setState] = useState<AppState | null>(null);
  const [stateError, setStateError] = useState<string | null>(null);
  const state = own && signin ? { ...own, signin } : own;
  const [page, setPage] = useState<PageId>("home");
  const [draft, setDraftState] = useState<Bundle>(emptyBundle());
  const [draftBase, setDraftBase] = useState("");
  const [draftReady, setDraftReady] = useState(false);
  // An object: a retry that fails the same way arms the next one.
  const [draftError, setDraftError] = useState<{ message: string } | null>(null);
  const [saveError, setSaveError] = useState<{ message: string; code?: string } | null>(null);
  const [live, setLive] = useState<Live | null>(null);
  const [liveError, setLiveError] = useState<string | null>(null);
  const [{ changes, split, comparedWith }, setCompared] = useState<Pick<Ctx, "changes" | "split" | "comparedWith">>({ changes: [], split: [], comparedWith: [] });
  const [invalid, setInvalid] = useState<string | null>(null);
  const [publishing, setPublishing] = useState(false);
  const [teamDraft, setTeamDraft] = useState<TeamDraft | null>(null);
  const [accessDraft, setAccessDraft] = useState<Ctx["accessDraft"]>(null);
  const teamEdited = useRef(false);
  const [reviewing, setReviewing] = useState<Proposal | null>(null);
  // A signed-in key holder unlocks the keys from here.
  const [unlocking, setUnlocking] = useState(false);
  const { show, node } = useToast();

  const reload = useCallback(() => api.state().then((s) => (setState(s), setStateError(null)), (e) => setStateError(e.message)), []);
  const acc = access(!!state?.unlocked, state?.signin);
  const usable = acc.vault || (acc.session && acc.roles.length > 0);
  useEffect(() => void reload(), [reload]);

  // Only the newest check's answer counts: an older, slower one must not overwrite it.
  const liveSeq = useRef(0);
  // Checks answered so far: each one arms the next retry, also when it failed the same way.
  const [checks, setChecks] = useState(0);
  const reloadLive = useCallback(() => {
    const n = ++liveSeq.current;
    return api.live().then(
      (l) => void (n === liveSeq.current && (setLive(l), setLiveError(null), setChecks((c) => c + 1))),
      (e) => void (n === liveSeq.current && (setLiveError(e.message), setChecks((c) => c + 1))),
    );
  }, []);

  // Only the newest load counts, as for the live check.
  const draftSeq = useRef(0);
  const loadDraft = (fromLive = false) => {
    const n = ++draftSeq.current;
    invoke<[Bundle, string]>("policy_draft", { live: fromLive }).then(
      ([b, base]) => {
        if (n !== draftSeq.current) return;
        setDraftState(b);
        setDraftBase(base);
        setDraftReady(true);
        setDraftError(null);
        if (!fromLive) setSaveError(null);
        if (fromLive) saveDraft(b, base);
        // Grants are renewed while the keys are unlocked (docs/management.md).
        if (can(acc, "sign")) invoke<GrantsInfo>("grants_info", { bundle: b }).then((g) => {
          const due = toRenew(g);
          if (due.length) show(`Health monitoring: renew the enrolment grant of ${due.map(([k]) => k.replace(/^profile:(.*)$/, "the $1 profile").replace(/^group:/, "group ")).join(", ")} on the Policy page, then publish.`);
        }, () => {});
      },
      (e) => void (n === draftSeq.current && setDraftError({ message: e.message })),
    );
  };
  useEffect(() => {
    if (!usable) return;
    setDraftReady(false);
    setDraftError(null);
    loadDraft();
    reloadLive();
  }, [usable, state?.unlocked, state?.signin.signed_in, state?.settings.server]);

  // A check that failed or that a relay did not answer (network not up yet, a relay restarting)
  // is asked again every 30 s until every relay answers; before, it stayed as it was until a
  // manual "Check again".
  const retry = usable && incomplete(live, liveError);
  useEffect(() => {
    if (!retry) return;
    const t = setTimeout(reloadLive, 30_000);
    return () => clearTimeout(t);
  }, [retry, checks]);
  useEffect(() => {
    if (!usable || !draftError) return;
    const t = setTimeout(loadDraft, 30_000);
    return () => clearTimeout(t);
  }, [usable, draftError]);

  useEffect(() => {
    if (!usable || !draftReady) return;
    const [base, others] = [live?.bundle ?? null, live?.split ?? []];
    let current = true;
    const diff = (from: Bundle | null) => invoke<Change[]>("policy_diff", { from, to: draft });
    Promise.all([base, ...others.map((o) => o.doc)].map(diff)).then(
      ([changes, ...rest]) => {
        if (!current) return;
        setCompared({ changes, split: others.map((o, i) => ({ server: o.server, changes: rest[i] })), comparedWith: base ? [base, ...others.map((o) => o.doc)] : [] });
        // The draft is the live policy: what is changed from here on starts from it.
        if (live?.hash && !changes.length) setDraftBase(live.hash);
      },
      () => void (current && setCompared({ changes: [], split: [], comparedWith: [] })),
    );
    invoke("policy_check", { bundle: draft }).then(() => setInvalid(null), (e) => setInvalid(e.message));
    return () => void (current = false);
  }, [draft, draftReady, live, usable]);

  const setDraft = (b: Bundle, base = draftBase) => {
    if (!draftReady) return;
    setDraftState(b);
    setDraftBase(base);
    saveDraft(b, base);
  };
  const saveSeq = useRef(0);
  const saveDraft = (b: Bundle, base: string) => {
    // Only the newest save counts, as for the live check.
    const n = ++saveSeq.current;
    invoke("policy_save_draft", { bundle: b, base }).then(
      () => void (n === saveSeq.current && setSaveError(null)),
      (e) => void (n === saveSeq.current && setSaveError(e)),
    );
  };

  const resetDraft = (empty = false) => {
    if (!empty) return loadDraft(true);
    draftSeq.current++;
    setDraftState(emptyBundle());
    setDraftBase("");
    setDraftReady(true);
    setDraftError(null);
    saveDraft(emptyBundle(), "");
  };

  if (!state)
    return stateError ? (
      <div className="flex flex-col items-start gap-4 p-8">
        <ErrorText error={stateError} />
        <Button onClick={reload}>Try again</Button>
      </div>
    ) : null;
  if (!usable || unlocking)
    return SERVICE ? null : (
      <Gate
        state={state}
        onDone={() => {
          setUnlocking(false);
          reload();
        }}
        onCancel={unlocking ? () => setUnlocking(false) : undefined}
      />
    );

  const pages = PAGES.filter((p) => pageAllowed(p.id, acc));
  const Page = (pages.find((p) => p.id === page) ?? pages[0]).el;
  const signOut = async () => {
    if (SERVICE) {
      // It is kept only in this page (the policy draft: lib/web-shell.ts asks).
      if (teamDraft && teamEdited.current && !(await ask("Your changes to the team document are not proposed. Sign out anyway? They are lost then.", { title: "Sign out", kind: "warning" }))) return;
      return invoke("signin_out").catch((e) => show(`Not signed out: ${e.message}`));
    }
    await invoke("signin_out");
    setReviewing(null);
    await reload();
  };
  const ctx: Ctx = {
    state,
    reload,
    draft,
    setDraft,
    draftBase,
    draftStale: draftReady && changes.length > 0 && !!live?.hash && live.hash !== draftBase,
    draftReady,
    draftError: draftError?.message ?? null,
    saveError: saveError?.message ?? null,
    draftElsewhere: saveError?.code === "tab",
    loadDraft: () => loadDraft(),
    resetDraft,
    live,
    liveError,
    reloadLive,
    changes,
    split: draftReady ? split : [],
    comparedWith,
    dirty: draftReady && changes.length > 0,
    invalid,
    // Without signing rights the policy page proposes (policy editors) or only shows.
    publish: () => (can(acc, "sign") ? setPublishing(true) : setPage("policy")),
    toast: show,
    go: setPage,
    teamDraft,
    setTeamDraft,
    accessDraft,
    setAccessDraft,
    teamEdited,
    access: acc,
    can: (x) => can(acc, x),
    reviewing,
    setReviewing,
  };

  return (
    <AppCtx.Provider value={ctx}>
      <div className="flex h-full">
        <nav className="flex w-56 shrink-0 flex-col gap-0.5 border-r border-hairline bg-parchment p-3" aria-label="Sections">
          <div className="mb-4 flex items-center gap-2 px-2 pt-2">
            <svg width={22} height={22} viewBox="0 0 1024 1024" aria-hidden className="text-on-accent">
              <rect x="64" y="64" width="896" height="896" rx="216" fill="var(--accent)" />
              <rect x="236" y="300" width="352" height="248" rx="44" fill="none" stroke="currentColor" strokeWidth="56" />
              <rect x="436" y="476" width="352" height="248" rx="44" fill="currentColor" fillOpacity="0.25" stroke="currentColor" strokeWidth="56" />
            </svg>
            <span className="text-callout font-semibold">Tether Manage</span>
          </div>
          {pages.map(({ id, label, icon: Icon }) => (
            <button
              key={id}
              onClick={() => setPage(id)}
              aria-current={page === id ? "page" : undefined}
              className={`flex h-9 items-center gap-2.5 rounded-md px-2.5 text-left text-caption ${page === id ? SELECTED : "text-ink-80 hover:bg-tile-2"}`}
            >
              <Icon size={16} strokeWidth={1.75} className={page === id ? "text-on-accent" : "text-muted"} />
              {label}
              {id === "policy" && ctx.dirty && (
                <span className={`ml-auto rounded-full px-1.5 text-footnote ${page === id ? "bg-on-accent/25 text-on-accent" : "bg-accent text-on-accent"}`} title="Unpublished changes">
                  {changes.length}
                </span>
              )}
            </button>
          ))}
          <div className="mt-auto px-2.5 pb-1">
            <p className="truncate text-footnote text-muted" title={state.servers.join("\n")}>
              {state.servers.length} relay{state.servers.length === 1 ? "" : "s"}
            </p>
            {acc.session && (
              <div className="mt-2 text-footnote">
                <p className="truncate font-semibold" title={state.signin.upn}>
                  {state.signin.name}
                </p>
                <p className="text-muted">{acc.roles.length ? acc.roles.map((r) => ROLE_TEXT[r]).join(", ") : "No Tether Manage role"}</p>
                {state.signin.alarm && (
                  <p role="alert" className="mt-1 text-danger">
                    {state.signin.alarm}
                  </p>
                )}
                <button onClick={signOut} className="mt-1 flex items-center gap-1.5 text-accent">
                  <LogOut size={12} /> Sign out
                </button>
              </div>
            )}
            {acc.vault ? (
              <button
                onClick={async () => {
                  await invoke("keys_lock");
                  await reload();
                }}
                className="mt-2 flex items-center gap-1.5 text-footnote text-accent"
              >
                <Lock size={12} /> Lock
              </button>
            ) : (
              acc.roles.includes("key-holder") &&
              state.exists && (
                <button onClick={() => setUnlocking(true)} className="mt-2 flex items-center gap-1.5 text-footnote text-accent">
                  <Unlock size={12} /> Unlock the keys
                </button>
              )
            )}
            {acc.vault && acc.session && !can(acc, "sign") && <p className="mt-1 text-footnote text-warn">Signed in without the KeyHolder role: the keys do not sign.</p>}
          </div>
        </nav>
        <main className="flex min-w-0 flex-1 flex-col">
          <PolicyBar />
          <div className="min-h-0 flex-1 overflow-auto">
            <div className="mx-auto max-w-[1180px] px-8 py-8">
              <Page />
            </div>
          </div>
        </main>
      </div>
      {!SERVICE && publishing && <PolicyPublish onClose={() => setPublishing(false)} />}
      {node}
    </AppCtx.Provider>
  );
}
