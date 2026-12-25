import { expect, it } from "vitest";
import { t } from "./lang";
import { warningKey } from "./power";

it("a Mac gets its own warning, which names FileVault and not TetherQS", () => {
  expect(warningKey("restart", true, true)).toBe("restart.service");
  expect(warningKey("restart", true, false)).toBe("restart.qs");
  expect(t(warningKey("restart", false, false))).toMatch(/FileVault/);
  expect(t(warningKey("restart", false, false))).not.toMatch(/TetherQS/);
  expect(warningKey("lock", true, false)).toBe("lock.qs");
  expect(warningKey("lock", false, false)).toBe("lock.other");
});
