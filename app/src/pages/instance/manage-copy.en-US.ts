import type { Copy } from "../../lib/i18n";
import type * as zh from "./manage-copy.zh-CN";

export const MANAGE_COPY = {
  description: "Instance description",
  placeholder: "Optional. Shown on the library card and Overview tab",
  save: "Save",
  shareTitle: "Share game settings with other instances",
  share: "Apply to other instances…",
  restore: "Restore previous settings…",
  upgradeTitle: "Game and loader upgrades",
  upgrade: "Upgrade version…",
  revert: "Revert upgrade…",
} satisfies Copy<typeof zh.MANAGE_COPY>;
