// 勾选存档列表文案的英文译表。
import type { Copy } from "../../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const WORLD_PICKER_COPY = {
  listLabel: "Worlds",
  selectAll: "Select all",
  picked: (picked, total) => `${picked}/${total} selected`,
  pick: (name) => `Select ${name}`,
  lastPlayed: (relative) => `Last played ${relative}`,
  neverPlayed: "Not played yet",
} satisfies Copy<typeof zh.WORLD_PICKER_COPY>;
