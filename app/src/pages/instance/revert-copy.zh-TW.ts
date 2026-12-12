// 回滚升级确认框文案的繁体中文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./revert-copy.zh-CN";

export const REVERT_COPY = {
  title: (name) => `將「${name}」回復至升級前？`,
  confirm: "回復",
  restore: (from, to) => `遊戲版本與載入器將從 ${to} 還原為 ${from}。`,
  unfinished: (from, to) => `上次升級至 ${to} 未完成。回復後將還原為升級前的 ${from}。`,
  modsRolledBack: (count) => `${count} 個模組將回復至更新前的版本。`,
  modsReenabled: (count) => `將重新啟用升級時停用的 ${count} 個模組。`,
  paragraph: (sentences) => sentences.join(""),
  worldsKept: "存檔不會隨之回復。",
  backupsLead: "升級前已備份下列存檔：",
  backupsHint: "如需還原存檔，請在存檔備份中手動選擇升級前的備份。",
} satisfies Copy<typeof zh.REVERT_COPY>;
