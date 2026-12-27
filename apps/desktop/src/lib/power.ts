/** Text of the question before locking or restarting the remote computer. `service`: the host said that
 * it runs as the Windows service. A Mac does not say whether unattended access is installed there. */
export function warningKey(what: "lock" | "restart", windows: boolean, service: boolean) {
  return `${what}.${service ? "service" : windows ? "qs" : "other"}` as const;
}
