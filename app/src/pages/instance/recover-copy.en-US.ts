// 「从备份恢复」弹窗文案的英文译表。各条的用处见简体中文源表 recover-copy.zh-CN.ts。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./recover-copy.zh-CN";

const count = (n: number, one: string, other: string) => `${n} ${n === 1 ? one : other}`;

export const RECOVER_WORLD_COPY = {
  open: "Restore from backup",
  subtitle: (instance) => `Restore as a new world in “${instance}”`,
  missingTitle: "Deleted from this instance",
  elsewhereTitle: "From other instances",
  sourceInstance: (instance) => `Instance “${instance}”`,
  sourceDeleted: (instance) => `Deleted instance “${instance}”`,
  sourceShared: "Shared worlds",
  rowMeta: (source, moment) => `${source} · ${moment}`,
  showOlder: (n) => `Show ${count(n, "older backup", "older backups")}`,
  hideOlder: "Hide older backups",
  restore: "Restore",
  restoreLabel: (world, moment) => `Restore “${world}” from ${moment}`,
  emptyTitle: "No worlds to restore",
  emptyBody: "Deleted worlds and worlds from other instances appear here when they have backups.",
  loadError: "Couldn't read the worlds that can be restored",
  retry: "Retry",
  unreadable: (n) => `Couldn't read the backup list of ${count(n, "world", "worlds")}, so ${n === 1 ? "it isn't" : "they aren't"} listed.`,
  confirm: (world, moment, instance) => ({
    title: `Restore “${world}”?`,
    body: `The world will be restored to how it was at ${moment} and added to “${instance}” as a new world. Existing worlds won't be affected.`,
    confirmLabel: "Restore world",
  }),
} satisfies Copy<typeof zh.RECOVER_WORLD_COPY>;
