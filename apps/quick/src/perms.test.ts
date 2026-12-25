// node --test src/perms.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import type { Client } from "./ipc.ts";
import { agentLine, consentsAfter, filesOffCloses } from "./perms.ts";

const client = (id: number, is_file_transfer: boolean, authorized = true) => ({ id, is_file_transfer, authorized }) as Client;

test("recording questions wait for each other and go with their connection", () => {
  const ask = (conn_id: number, text = "") => ({ conn_id, peer_name: `t${conn_id}`, text });
  let open = consentsAfter([], "record_consent_request", ask(1));
  open = consentsAfter(open, "record_consent_request", ask(2));
  assert.deepEqual(open.map((c) => c.conn_id), [1, 2]);
  // Asked again: once in the list, in its old place.
  assert.deepEqual(consentsAfter(open, "record_consent_request", ask(1, "again")), [ask(1, "again"), ask(2)]);
  assert.deepEqual(consentsAfter(open, "chat", { id: 1 }), open);
  assert.deepEqual(consentsAfter(open, "remove_connection", { id: 1 }).map((c) => c.conn_id), [2]);
});

test("Files off ends a stand-alone file transfer and a session's companions, not a pending request", () => {
  assert.deepEqual(filesOffCloses(client(1, true), []).map((x) => x.id), [1]);
  assert.deepEqual(filesOffCloses(client(2, false), [client(3, true), client(4, true)]).map((x) => x.id), [3, 4]);
  assert.deepEqual(filesOffCloses(client(5, true, false), []), []);
});

test("the customer reads how an install or removal of the health agent ended", () => {
  const line = (action: string, outcome: string) => agentLine({ id: 1, action, outcome });
  assert.equal(line("install", "installed"), "agent.installed");
  assert.equal(line("install", "failed"), "agent.install.failed");
  assert.equal(line("install", "not-installed"), "agent.install.asked");
  assert.equal(line("remove", "removed-by-tether"), "agent.removed");
  assert.equal(line("remove", "failed"), "agent.remove.failed");
  assert.equal(line("remove", "installed"), "agent.remove.asked");
  for (const p of [{ id: 1, action: "status", outcome: "installed" }, null, undefined, "install"]) assert.equal(agentLine(p), null);
});
