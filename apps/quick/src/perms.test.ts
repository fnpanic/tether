// node --test src/perms.test.ts
import { test } from "node:test";
import assert from "node:assert/strict";
import type { Client } from "./ipc.ts";
import { filesOffCloses } from "./perms.ts";

const client = (id: number, is_file_transfer: boolean, authorized = true) => ({ id, is_file_transfer, authorized }) as Client;

test("Files off ends a stand-alone file transfer and a session's companions, not a pending request", () => {
  assert.deepEqual(filesOffCloses(client(1, true), []).map((x) => x.id), [1]);
  assert.deepEqual(filesOffCloses(client(2, false), [client(3, true), client(4, true)]).map((x) => x.id), [3, 4]);
  assert.deepEqual(filesOffCloses(client(5, true, false), []), []);
});
