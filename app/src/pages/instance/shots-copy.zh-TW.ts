// 實例螢幕截圖文案的繁體中文譯表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./shots-copy.zh-CN";

export const SHOTS_COPY = {
  title: "螢幕截圖",
  count: (n) => `${n} 張螢幕截圖`,
  emptySubtitle: "在遊戲中按 F2 截圖後將顯示在此處",
  emptyTitle: "尚無螢幕截圖",
  emptyBody: "在遊戲中按 F2 截圖後，螢幕截圖將顯示在此處。",
  error: "無法讀取螢幕截圖",
  viewAll: "檢視全部",
  openFolder: "開啟螢幕截圖資料夾",
  moment: (date, time) => `${date} ${time}`,
  open: (moment) => `檢視 ${moment} 的螢幕截圖`,
  summary: (n, bytes) => `${n} 張 · ${formatBytes(bytes)}`,
  dayCount: (n) => `${n} 張`,
  select: (moment) => `選取 ${moment} 的螢幕截圖`,
  startSelecting: "選取",
  finishSelecting: "完成",
  selected: (n) => `已選取 ${n} 張`,
  clearSelection: "取消選取",
  trash: "移至資源回收筒",
  trashed: (n) => `已將 ${n} 張螢幕截圖移至資源回收筒`,
  back: "全部螢幕截圖",
  previous: "上一張",
  next: "下一張",
  detail: (index, total, size, bytes) =>
    [`${index} / ${total}`, size === null ? null : `${size.width} × ${size.height}`, formatBytes(bytes)].filter((part) => part !== null).join(" · "),
  copy: "複製",
  copied: "已複製",
  reveal: "開啟所在資料夾",
  setAsCover: "設為卡片背景",
  coverSet: "已設為卡片背景",
  imageFailed: "無法顯示此螢幕截圖",
  copyFailed: "無法複製螢幕截圖",
  trashFailed: "無法將螢幕截圖移至資源回收筒",
} satisfies Copy<typeof zh.SHOTS_COPY>;
