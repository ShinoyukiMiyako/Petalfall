// 回滚升级确认框文案的英文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./revert-copy.zh-CN";

export const REVERT_COPY = {
  title: (name) => `Roll back the upgrade of “${name}”?`,
  confirm: "Roll back",
  restore: (from, to) => `The game version and loader will change from ${to} back to ${from}.`,
  unfinished: (from, to) => `The last upgrade to ${to} didn't finish. Rolling back will restore ${from}, the version before the upgrade.`,
  modsRolledBack: (count) => (count === 1 ? "The update to 1 mod will be rolled back." : `The updates to ${count} mods will be rolled back.`),
  modsReenabled: (count) => `${count === 1 ? "1 mod" : `${count} mods`} disabled during the upgrade will be enabled again.`,
  paragraph: (sentences) => sentences.join(" "),
  worldsKept: "Worlds aren't rolled back.",
  backupsLead: "These worlds were backed up before the upgrade:",
  backupsHint: "To restore a world, open its backups and choose the one made before the upgrade.",
} satisfies Copy<typeof zh.REVERT_COPY>;
