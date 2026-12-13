// 勾选存档列表文案的繁体中文译表。
import type { Copy } from "../../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const WORLD_PICKER_COPY = {
  listLabel: "存檔",
  selectAll: "全選",
  picked: (picked, total) => `已勾選 ${picked}/${total}`,
  pick: (name) => `選取 ${name}`,
  lastPlayed: (relative) => `最近遊玩：${relative}`,
  neverPlayed: "尚未進入",
} satisfies Copy<typeof zh.WORLD_PICKER_COPY>;
