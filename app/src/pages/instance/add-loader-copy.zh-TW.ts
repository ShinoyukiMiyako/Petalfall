// 为原版实例安装加载器弹窗文案的繁体中文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./add-loader-copy.zh-CN";

export const ADD_LOADER_COPY = {
  title: "安裝載入器",
  subtitle: (name, mcVersion) => `「${name}」· 遊戲版本 ${mcVersion}`,
  action: "安裝載入器",
  versionUnknown: "無法辨識此實例的遊戲版本",
  installing: (pct) => `安裝載入器中 ${pct}`,

  loader: "載入器",
  loaderVersion: "載入器版本",
  loaderUnsupported: "不支援此遊戲版本",

  onCopy: "在副本上安裝",
  onCopyHint: "先複製此實例，再為副本安裝載入器。原實例保持不變。",

  worldsHint: "安裝載入器後，此實例將使用獨立的資料夾，不再與其他實例共用存檔。請勾選要複製到此實例的存檔，遊戲目錄中的原存檔保持不變。",
  worldsHintCopy: "副本將使用獨立的資料夾，不再與其他實例共用存檔。請勾選要複製到副本的存檔，遊戲目錄中的原存檔保持不變。",
  noWorlds: "遊戲目錄中尚無存檔。",
  carriedSettings: "遊戲設定（按鍵設定、顯示距離等）、伺服器清單與 OptiFine 設定將一併複製。",
  notCarried: "共用資料夾中的模組、資源包、光影與 config 不會複製。",
  worldsError: (reason) => `無法讀取存檔清單：${reason}`,
  backup: (count, bytes) => (count === 0 ? "此實例尚無存檔，無需備份。" : `安裝前將先備份 ${count} 個存檔（約 ${formatBytes(bytes)}）。`),
  backupPending: "安裝前將先備份每個存檔。",
  modpack: "安裝後將無法再透過整合包更新。",

  checking: "正在檢查…",
  checkError: (reason) => `檢查失敗：${reason}`,
  blockedTitle: "目前無法安裝載入器",
  retry: "重試",

  cancel: "取消",
  confirm: "安裝",
  needLoader: "請選擇載入器",
  loadingVersions: "正在讀取載入器版本",
  versionsFailed: "無法讀取載入器版本。請重試後再安裝",
  checkingReason: "正在檢查",
  checkFailedReason: "檢查失敗。請重試後再安裝",
  worldsLoadingReason: "正在讀取存檔清單",
  worldsFailedReason: "無法讀取存檔清單。請重試後再安裝",
} satisfies Copy<typeof zh.ADD_LOADER_COPY>;
