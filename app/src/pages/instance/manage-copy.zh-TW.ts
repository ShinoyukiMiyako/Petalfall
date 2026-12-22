import type { Copy } from "../../lib/i18n";
import type * as zh from "./manage-copy.zh-CN";

export const MANAGE_COPY = {
  description: "實例簡介",
  placeholder: "選填，會顯示在實例庫卡片和「總覽」頁面",
  save: "儲存",
  shareTitle: "將遊戲設定同步至其他實例",
  share: "套用到其他實例…",
  restore: "還原套用前的設定…",
  upgradeTitle: "升級遊戲版本與載入器",
  upgrade: "升級版本…",
  revert: "還原至升級前的版本…",
} satisfies Copy<typeof zh.MANAGE_COPY>;
