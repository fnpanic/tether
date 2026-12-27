import { beforeEach, describe, expect, it, vi } from "vitest";

// The backend: what the host list file holds (or that reading it fails) and every command the page sent.
const backend = { file: null as string | null | Error, calls: [] as string[], on: {} as Record<string, (a: any) => unknown> };
vi.mock("../ipc", () => ({
  invoke: async (cmd: string, args?: unknown) => {
    backend.calls.push(cmd);
    if (backend.on[cmd]) return backend.on[cmd](args);
    if (cmd !== "hosts_store_load") return undefined;
    if (backend.file instanceof Error) throw backend.file.message;
    return backend.file;
  },
}));
vi.stubGlobal("window", globalThis);

const { actions, flush, readStore, removeText, teamSync, useHosts } = await import("./store");

const saved = async () => {
  actions.setNotes("1", "edited");
  await flush();
  return backend.calls.includes("hosts_store_save");
};

beforeEach(() => {
  backend.calls = [];
  backend.on = {};
  useHosts.setState({ team: {} });
});

describe("host list file", () => {
  it("only a missing file is a fresh store", () => {
    expect(readStore("").block).toMatch(/damaged/);
    expect(readStore(null)).toEqual({ store: { v: 1, hosts: {}, tags: {}, rules: [], searches: [] } });
    expect(readStore('{"v":1,"hosts":{"1":{"name":"n"}}}')).toEqual({ store: { v: 1, hosts: { "1": { name: "n" } }, tags: {}, rules: [], searches: [] } });
    expect(readStore('{"v":1,"hosts":{"1":').block).toMatch(/damaged/);
    expect(readStore("[]").block).toMatch(/damaged/);
    const newer = readStore('{"v":2,"hosts":{"1":{"name":"n"}}}');
    expect(newer.block).toMatch(/newer version/);
    expect(newer.store.hosts).toEqual({ "1": { name: "n" } });
  });
  it("is saved after a normal load", async () => {
    backend.file = '{"v":1,"hosts":{"1":{"name":"n"}}}';
    await actions.load();
    expect(useHosts.getState().saveError).toBeUndefined();
    expect(await saved()).toBe(true);
  });
  it.each([
    ["damaged", '{"v":1,"hosts":{"1":'],
    ["from a newer version", '{"v":2,"hosts":{}}'],
    ["unreadable", new Error("Access is denied.")],
  ])("is never written over when it is %s", async (_, file) => {
    backend.file = file;
    await actions.load();
    expect(useHosts.getState().loaded).toBe(true);
    expect(useHosts.getState().saveError).toMatch(/hosts\.json.*not saved.*(delete it|Update Tether|try again)/);
    expect(await saved()).toBe(false);
  });
});

/** A stand-in for the relays' shared documents; `up`: the one that answers. */
function relays(docs: Record<string, { rev: number; hosts: Record<string, { name: string }> }>) {
  const r = { up: "A", docs, puts: [] as string[] };
  backend.on.team_tags_get = () => ({ relay: r.up, only: Object.keys(docs).length === 1, rev: docs[r.up].rev, doc: { v: 1, hosts: docs[r.up].hosts } });
  backend.on.team_tags_put = (a: { relay: string; rev: number; doc: string }) => {
    r.puts.push(a.relay);
    if (a.rev !== docs[a.relay].rev) return { ok: false, conflict: { rev: docs[a.relay].rev, doc: { v: 1, hosts: docs[a.relay].hosts } } };
    docs[a.relay] = { rev: a.rev + 1, hosts: JSON.parse(a.doc).hosts };
    return { ok: true, rev: a.rev + 1 };
  };
  return r;
}
const member = async (hosts: Record<string, { name: string }>, extra = {}) => {
  backend.file = JSON.stringify({ v: 1, hosts, team: { enabled: true, showOrg: false, ...extra } });
  backend.on.team_identity = () => ({ key: "k", fingerprint: "f" });
  backend.on.team_me = () => ({ name: "W", write: true, audit: false });
  await actions.load();
  useHosts.setState({ team: { me: { name: "W", write: true, audit: false } } });
  await vi.waitFor(() => expect(useHosts.getState().store.team?.synced).toBeTruthy());
};
const names = () => Object.keys(useHosts.getState().store.hosts).sort();

describe("team sync over several relays", () => {
  it("switching A, B, A with edits on both loses nothing", async () => {
    const r = relays({ A: { rev: 5, hosts: { h1: { name: "1" }, h2: { name: "2" } } }, B: { rev: 3, hosts: { h1: { name: "1" } } } });
    await member({ h1: { name: "1" }, h2: { name: "2" } });
    r.up = "B";
    actions.setName("h3", "3");
    await teamSync();
    expect(names()).toEqual(["h1", "h2", "h3"]);
    // Meanwhile a colleague adds one on A.
    r.docs.A = { rev: 6, hosts: { ...r.docs.A.hosts, h4: { name: "4" } } };
    r.up = "A";
    actions.setName("h5", "5");
    await teamSync();
    expect(names()).toEqual(["h1", "h2", "h3", "h4", "h5"]);
    expect(Object.keys(r.docs.A.hosts).sort()).toEqual(names());
    // Both are known now: a removal on one reaches the other too.
    r.up = "B";
    await teamSync();
    actions.setName("h1", "");
    await teamSync();
    r.up = "A";
    await teamSync();
    expect(names()).toEqual(["h2", "h3", "h4", "h5"]);
    expect(Object.keys(r.docs.A.hosts).sort()).toEqual(names());
    expect(Object.keys(r.docs.B.hosts).sort()).toEqual(names());
  });

  // As 0.6 wrote it: one base, without its relay.
  const old = { base: { v: 1, hosts: { h1: { name: "old" }, h2: { name: "2" } } }, rev: 8 };
  const stale = { h1: { name: "old" }, h2: { name: "2" } };

  it("the base of 0.6 still counts with one relay: a colleague's rename and removal stay", async () => {
    const r = relays({ A: { rev: 9, hosts: { h1: { name: "new" } } } });
    await member(stale, old);
    expect(useHosts.getState().store.hosts).toEqual({ h1: { name: "new" } });
    expect(r.puts).toEqual([]);
    expect(useHosts.getState().store.team).not.toHaveProperty("base");
    expect(useHosts.getState().store.team).not.toHaveProperty("rev");
  });

  it("with several relays the base of 0.6 deletes nothing, and the team's names win", async () => {
    const r = relays({ A: { rev: 9, hosts: { h1: { name: "new" } } }, B: { rev: 1, hosts: {} } });
    await member(stale, old);
    expect(r.docs.A.hosts).toEqual({ h1: { name: "new" }, h2: { name: "2" } });
    // Another relay later: what was just synced is newer than what is there.
    r.docs.B = { rev: 2, hosts: { h1: { name: "older" } } };
    r.up = "B";
    await teamSync();
    expect(r.docs.B.hosts).toEqual(r.docs.A.hosts);
  });

  it("a relay restored from an older backup deletes nothing", async () => {
    const r = relays({ A: { rev: 9, hosts: { h1: { name: "1" }, h2: { name: "2" } } } });
    await member({ h1: { name: "1" }, h2: { name: "2" } });
    r.docs.A = { rev: 4, hosts: {} };
    await teamSync();
    expect(names()).toEqual(["h1", "h2"]);
    expect(Object.keys(r.docs.A.hosts).sort()).toEqual(["h1", "h2"]);
  });

  it("a removal during the push is kept", async () => {
    const r = relays({ A: { rev: 1, hosts: {} } });
    await member({});
    const put = backend.on.team_tags_put;
    backend.on.team_tags_put = (a) => (actions.setName("h1", ""), put(a));
    actions.setName("h1", "1");
    await teamSync();
    expect(names()).toEqual([]);
    backend.on.team_tags_put = put;
    await teamSync();
    expect(r.docs.A.hosts).toEqual({});
  });

  it("a refresh during a sync does not leave it 'syncing'", async () => {
    relays({ A: { rev: 1, hosts: {} } });
    await member({});
    let sent = () => {};
    let me = () => {};
    const get = backend.on.team_tags_get;
    backend.on.team_tags_get = async (a) => (await new Promise<void>((r) => (sent = r)), get(a));
    backend.on.team_me = async () => (await new Promise<void>((r) => (me = r)), { name: "W", write: true, audit: false });
    const sync = teamSync();
    const refresh = actions.teamRefresh();
    await vi.waitFor(() => expect(backend.calls.at(-1)).toBe("team_me"));
    backend.on.team_tags_get = get;
    sent();
    await sync;
    me();
    await refresh;
    expect(useHosts.getState().team.syncing).toBe(false);
  });

  it("removing hosts removes them for the team, and the dialog says so", async () => {
    const r = relays({ A: { rev: 1, hosts: { h1: { name: "1" }, h2: { name: "2" } } } });
    await member({ h1: { name: "1" }, h2: { name: "2" } });
    await actions.remove(["h1"]);
    await teamSync();
    expect(Object.keys(r.docs.A.hosts)).toEqual(["h2"]);
    expect(removeText(true, false)).toMatch(/for your whole team/);
    expect(removeText(true, true)).toMatch(/managed by your team and stay/);
    expect(removeText(false, false)).toMatch(/on this PC/);
    expect(removeText(false, false)).not.toMatch(/whole team/);
  });
});

describe("team member without write permission", () => {
  it("keeps the team's names, tags, rules and searches; notes and pins stay editable", async () => {
    backend.file = '{"v":1,"hosts":{"1":{"name":"team","tags":["a"]}},"rules":[{"id":"r","tag":"t","when":"x"}],"team":{"enabled":true}}';
    await actions.load();
    useHosts.setState({ team: { me: { name: "Ro", write: false, audit: false } } });
    actions.setName("1", "mine");
    actions.addTags(["1"], ["b"]);
    actions.removeTags(["1"], ["a"]);
    actions.setNotes("1", "note");
    actions.setPinned(["1"], true);
    actions.addHost("2", "new", ["c"]);
    actions.setStore((s) => ({ ...s, rules: [], searches: [{ id: "s", name: "n", query: "q" }], tags: { a: { color: "red" } } }));
    await actions.remove(["1"]);
    const s = useHosts.getState().store;
    expect(s.hosts["1"]).toEqual({ name: "team", tags: ["a"] });
    expect(Object.keys(s.hosts["2"])).toEqual(["added"]);
    expect(s.rules).toHaveLength(1);
    expect(s.searches).toEqual([]);
    expect(s.tags).toEqual({});
    await flush();
  });
});

describe("prototype names", () => {
  it("an edit never writes a store entry for __proto__ or constructor", () => {
    useHosts.setState({ store: { v: 1, hosts: {}, tags: {}, rules: [], searches: [] } });
    actions.addTags(["__proto__", "constructor", "111111111"], ["x"]);
    const after = useHosts.getState().store.hosts;
    expect(Object.getPrototypeOf(after)).toBe(Object.prototype);
    expect(Object.keys(after)).toEqual(["111111111"]);
  });
});

describe("agent-only rows (m:<uuid>)", () => {
  it("are never written to the store or the shared document, and are dropped on load", async () => {
    useHosts.setState({ store: { v: 1, hosts: {}, tags: {}, rules: [], searches: [] } });
    actions.addTags(["m:dev-0001", "111111111"], ["x"]);
    actions.setName("m:dev-0001", "agent");
    actions.setNotes("m:dev-0001", "n");
    actions.setPinned(["m:dev-0001"], true);
    expect(Object.keys(useHosts.getState().store.hosts)).toEqual(["111111111"]);
    const { readShared } = await import("./sync");
    const { shared } = await import("./model");
    expect(Object.keys(readStore('{"v":1,"hosts":{"m:dev-0001":{"name":"a"},"1":{"name":"n"}}}').store.hosts)).toEqual(["1"]);
    expect(Object.keys(readShared({ hosts: { "m:dev-0001": { name: "a" }, "1": { name: "n" } } })!.hosts)).toEqual(["1"]);
    expect(Object.keys(shared({ v: 1, hosts: { "m:dev-0001": { name: "a" }, "1": { name: "n" } }, tags: {}, rules: [], searches: [] }).hosts)).toEqual(["1"]);
  });
});

describe("stored host IDs from before the health view", () => {
  it("stay editable, also outside the Tether ID characters (a direct IPv6 peer)", () => {
    const id = "[2001:db8::1]:21118";
    useHosts.setState({ store: { v: 1, hosts: { [id]: { name: "lab" } }, tags: {}, rules: [], searches: [] } });
    actions.addTags([id], ["site:lab"]);
    actions.setName(id, "lab printer");
    expect(useHosts.getState().store.hosts[id]).toEqual({ name: "lab printer", tags: ["site:lab"] });
  });
});

it("a relay without health reports: the footer's own words, not an error", async () => {
  backend.on = { team_me: () => ({}), team_status: () => { throw "unsupported: The server does not offer team access yet."; } };
  await actions.teamRefresh();
  expect(useHosts.getState().statusError).toBe("this relay does not report health");
});
