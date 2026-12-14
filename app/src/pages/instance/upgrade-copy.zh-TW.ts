// 升级游戏版本弹窗文案的繁体中文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./upgrade-copy.zh-CN";

export const UPGRADE_COPY = {
  title: "升級遊戲版本",
  subtitle: (name, current) => (current === null ? `「${name}」` : `「${name}」· 目前版本 ${current}`),

  targetLabel: "目標版本",
  gameVersion: "遊戲版本",
  loader: "載入器",
  loaderVersion: "載入器版本",
  showSnapshots: "顯示快照",
  currentOption: (id) => `${id}（目前）`,
  loaderUnsupported: "不支援所選的遊戲版本",
  recommendedOption: (version) => `${version}（建議）`,
  betaOption: (version) => `${version}（測試版）`,
  reading: "正在讀取…",
  manifestError: (reason) => `無法讀取遊戲版本清單：${reason}`,
  loaderVersionsError: (reason) => `無法讀取載入器版本：${reason}`,
  downgrade: "降級可能損毀存檔。",

  modeLabel: "升級方式",
  onCopy: "在副本上升級",
  onCopyHint: "先複製此實例，再升級副本。原實例保持不變。",
  copyName: "副本名稱",
  backup: (count, bytes) => (count === 0 ? "此實例尚無存檔，將直接就地升級。" : `將先備份 ${count} 個存檔（約 ${formatBytes(bytes)}），再就地升級。`),
  backupPending: "將先備份每個存檔，再就地升級。",
  extras: "資源包、光影與資料包不會隨升級更新。",
  modpack: "升級後將無法再透過整合包更新。",

  worldsLabel: "存檔",
  worldsHint: "升級後，此實例將使用獨立的資料夾，不再與其他實例共用存檔。請勾選要複製到此實例的存檔，遊戲目錄中的原存檔保持不變。",

  modsLabel: "模組",
  checking: "正在檢查模組的可用版本…",
  previewError: (reason) => `升級檢查失敗：${reason}`,
  retry: "重試",
  blockedTitle: "目前無法升級",
  noMods: "此實例尚無模組。",
  group: {
    migrate: "將更新",
    keep: "保持不變",
    unadapted: "尚未支援",
    unidentified: "無法辨識",
    lookup_failed: "查詢失敗",
  },
  groupTitle: (label, count) => `${label} · ${count}`,
  groupHint: {
    keep: "已安裝的版本適用於目標版本。",
    unadapted: "尚無適用於目標版本的檔案。",
    unidentified: "來源不明，無法查詢目標版本。",
  },
  unverified: "未確認",
  unverifiedHint: "標有「未確認」的版本未在平台上註明支援目標遊戲版本與載入器。",
  optifineMeta: (mcVersion) => `請另行安裝適用於 ${mcVersion} 的 OptiFine`,
  disabledTag: "已停用",
  versionChange: (from, to) => (from === null ? `更新到 ${to}` : `${from} → ${to}`),
  choice: { update: "更新", disable: "停用", keep: "保留" },
  choiceLabel: (name) => `「${name}」的處理方式`,

  cancel: "取消",
  confirm: "升級",
  needVersion: "請選擇遊戲版本",
  needLoader: "請選擇載入器",
  loadingLoaderVersions: "正在讀取載入器版本",
  loaderVersionsFailed: "無法讀取載入器版本。請重試後再升級",
  noLoaderVersions: (loader, mcVersion) => `尚無適用於 ${mcVersion} 的 ${loader} 版本`,
  checkingReason: "正在檢查升級",
  previewFailedReason: "升級檢查失敗。請重試後再升級",
  worldsLoadingReason: "正在讀取存檔清單",
  worldsFailedReason: "無法讀取存檔清單。請重試後再升級",
} satisfies Copy<typeof zh.UPGRADE_COPY>;
