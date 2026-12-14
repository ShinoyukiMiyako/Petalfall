// 切换版本隔离弹窗与设置页「切换中」横幅文案的繁体中文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./isolation-copy.zh-CN";

export const ISOLATION_SWITCH_COPY = {
  title: "切換版本隔離",
  lead: "切換後，此實例將改用另一個資料夾存放存檔與遊戲設定。原位置的存檔不會移動或刪除，但不再顯示於此實例中。共用資料夾中的模組、資源包、光影與 config 不會複製。",
  from: "原位置",
  to: "新位置",
  checking: "正在讀取存檔…",
  previewError: (reason) => `無法讀取原位置的存檔：${reason}`,
  retry: "重試",
  noMove: "此變更不會改變存檔的位置。",
  empty: "原位置沒有可複製的存檔或設定。",
  pickHint: "勾選的存檔將複製到新位置。",
  carrySettings: "同時複製遊戲設定（按鍵設定、顯示距離等）與伺服器清單",
  carrySettingsFiles: (files) => files.join("、"),
  cancel: "取消",
  switchOnly: "直接切換",
  copyAndSwitch: "複製並切換",
  checkingReason: "正在讀取存檔",
  previewFailedReason: "無法讀取原位置的存檔。請重試後再複製",
  emptyReason: "原位置沒有可複製的存檔或設定",
  nonePicked: "請選擇要複製的存檔或設定",
  switching: "正在複製存檔，完成後將切換版本隔離",
} satisfies Copy<typeof zh.ISOLATION_SWITCH_COPY>;
