import type { Client } from "./ipc.ts";

/** The connections switching Files off on card `c` ends (a running file transfer does not check
 * the switch): `c` itself if it is an accepted file transfer, and its companions. A request still
 * waiting for Accept is not closed. */
export const filesOffCloses = (c: Client, also: Client[]): Client[] => [c, ...also].filter((x) => x.is_file_transfer && x.authorized);
