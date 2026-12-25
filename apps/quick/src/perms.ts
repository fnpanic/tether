import type { Client, RecordConsent } from "./ipc.ts";

/** The open recording questions after a connection-manager event: one per connection, oldest first,
 * gone with the connection. */
export function consentsAfter(open: RecordConsent[], name: string, p: any): RecordConsent[] {
  // Asked again: in its place, so that the question on screen stays the same technician's.
  if (name === "record_consent_request") return open.some((c) => c.conn_id === p.conn_id) ? open.map((c) => (c.conn_id === p.conn_id ? p : c)) : [...open, p];
  if (name === "remove_connection") return open.filter((c) => c.conn_id !== p.id);
  return open;
}

/** The connections switching Files off on card `c` ends (a running file transfer does not check
 * the switch): `c` itself if it is an accepted file transfer, and its companions. A request still
 * waiting for Accept is not closed. */
export const filesOffCloses = (c: Client, also: Client[]): Client[] => [c, ...also].filter((x) => x.is_file_transfer && x.authorized);
