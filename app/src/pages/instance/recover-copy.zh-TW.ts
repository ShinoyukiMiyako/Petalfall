// 「从备份恢复」弹窗文案的繁体中文译表。各条的用处见简体中文源表 recover-copy.zh-CN.ts。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./recover-copy.zh-CN";

export const RECOVER_WORLD_COPY = {
  open: "從備份還原",
  subtitle: (instance) => `還原為「${instance}」中的新存檔`,
  missingTitle: "此實例中已刪除的存檔",
  elsewhereTitle: "其他實例的存檔",
  sourceInstance: (instance) => `實例「${instance}」`,
  sourceDeleted: (instance) => `已刪除的實例「${instance}」`,
  sourceShared: "共用存檔",
  rowMeta: (source, moment) => `${source} · ${moment}`,
  showOlder: (n) => `顯示較早的 ${n} 份備份`,
  hideOlder: "隱藏較早的備份",
  restore: "還原",
  restoreLabel: (world, moment) => `還原「${world}」${moment} 的備份`,
  emptyTitle: "尚無可還原的存檔",
  emptyBody: "已刪除的存檔與其他實例的存檔有備份時，將顯示在此處。",
  loadError: "無法讀取可還原的存檔",
  retry: "重試",
  unreadable: (n) => `無法解析 ${n} 個存檔的備份清單，這些存檔未列出。`,
  confirm: (world, moment, instance) => ({
    title: `還原「${world}」？`,
    body: `存檔將還原到 ${moment} 備份時的狀態，作為「${instance}」中的新存檔。現有存檔不受影響。`,
    confirmLabel: "還原存檔",
  }),
} satisfies Copy<typeof zh.RECOVER_WORLD_COPY>;
