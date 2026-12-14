// 桌面快捷方式文案的繁體中文譯表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./shortcut.zh-CN";

export const SHORTCUT_COPY = {
  create: "建立桌面捷徑",
  pickerAction: "建立捷徑",
  pickerTitle: "選擇捷徑使用的實例",
  pickerLabel: (server: string) => `選擇「${server}」捷徑使用的實例`,
  pickerEmptyTitle: "尚無可供捷徑使用的實例",
  pickerEmptyBody: "請建立 1.6 或更新版本的實例後再建立捷徑。",
  worldName: (instance: string, world: string) => `${instance} - ${world}`,
  serverName: (instance: string, server: string) => `${instance} - ${server}`,
  created: (name: string) => `已在桌面建立「${name}」的捷徑`,
  createError: "無法建立桌面捷徑",
  placeholder: "新建立的實例尚未安裝完成，完成後才能建立捷徑",
  launchError: "無法從捷徑啟動",
  invalid: "捷徑的參數無效。請重新建立捷徑",
  instanceGone: (name: string) => `找不到實例「${name}」，可能已被刪除或重新命名。請重新建立捷徑`,
  otherDirectoryBusy: "此實例位於其他遊戲目錄。有遊戲正在執行，或有任務正在使用目前的遊戲目錄，結束後才能切換",
  readError: "無法讀取捷徑的啟動要求",
} satisfies Copy<typeof zh.SHORTCUT_COPY>;
