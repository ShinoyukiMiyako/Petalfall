// 「从其他启动器导入」弹窗文案的繁体中文译表。

import { FOREIGN_LAUNCHER_LABEL, joinMixed } from "../../copy/common";
import { OFFICIAL_LAUNCHER_NAME as official } from "../../copy/common.zh-TW";
import { formatBytes, formatCount, formatMemory } from "../../domain/format";
import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./import-launcher-copy.zh-CN";

const { prism, multimc, modrinth_app: modrinthApp, curseforge } = FOREIGN_LAUNCHER_LABEL;

export const IMPORT_LAUNCHER_COPY = {
  title: "從其他啟動器匯入",

  readSettingsHint: "可讀取 PCL、HMCL 在目前遊戲目錄中儲存的版本設定。",
  readSettings: "讀取版本設定…",
  pickFolder: "選擇資料夾…",
  pickFailed: "無法開啟選擇資料夾的對話方塊",
  readingFolder: (path: string) => `正在讀取 ${path}…`,
  folderEmpty: "此資料夾中沒有實例",
  gameDirTitle: "此資料夾是其他啟動器的遊戲目錄",
  gameDirBody: (path: string) => `請在「遊戲目錄」中切換至或新增 ${path}，其中的版本將直接作為實例顯示，無需匯入。`,
  currentGameDirTitle: `此資料夾已是${APP_NAME_ZH_TW}目前的遊戲目錄`,
  currentGameDirBody: "其中的版本已顯示在實例庫中，無需匯入。",
  addedGameDirTitle: `此資料夾已是${APP_NAME_ZH_TW}的遊戲目錄`,
  addedGameDirBody: (path: string) => `請在「遊戲目錄」中切換至 ${path}，其中的版本將直接作為實例顯示，無需匯入。`,
  goGameDir: "前往遊戲目錄",
  scanningLabel: "正在尋找其他啟動器的實例",
  retry: "重試",
  emptyTitle: "沒有可匯入的實例",
  emptyBody: `在預設位置找不到 ${prism}、${multimc}、${modrinthApp}、${curseforge} 或 ${official}的實例。請選擇啟動器或實例所在的資料夾。`,
  instancesLabel: (launcher: string) => joinMixed(launcher, "中的實例"),
  instanceMeta: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
  partialTag: "部分元件不匯入",
  /** 原因自己就是完整的一句（「無法解析」之类；导入不了的只有原因那一段，如「不支援載入器」），不再加前缀。 */
  broken: (reason: string) => reason,

  profilesHint: "每個安裝設定將匯入為一個實例。",
  profileTitle: { latest_release: "最新版本", latest_snapshot: "最新快照", custom: "未命名的安裝設定" },
  profileMeta: (mcVersion: string, loader: string, folder: string) => `${mcVersion} · ${loader} · ${folder}`,
  defaultFolder: "預設遊戲資料夾",
  next: "下一步",
  nextNeedsPick: "請先勾選要匯入的實例",

  name: "名稱",
  files: (files: number, bytes: number) => `將複製 ${formatCount(files)} 個檔案，共 ${formatBytes(bytes)}`,
  links: (n: number) => `${n} 個連結不會複製`,
  showLinks: "檢視",
  hideLinks: "收合",
  linksLabel: "不會複製的連結",
  noSettings: "沒有需要移轉的啟動設定，匯入後使用全域設定",
  migrated: "將一併移轉",
  ignored: "以下設定不會移轉",
  ignoredLine: (key: string, reason: string) => `${key}：${reason}`,
  unsupported: "以下元件不會匯入",
  unsupportedList: (names: readonly string[]) => names.join("、"),
  keepSource: "匯入將複製實例檔案，其他啟動器中的原實例保持不變。",
  previewFailed: "無法讀取此實例",

  sharedNote: "多個安裝設定共用同一個遊戲資料夾時，存檔只隨其中最近遊玩的那個匯入，其餘實例不複製存檔；模組、資源包與設定每個實例各複製一份。",
  gameFolder: (path: string) => `遊戲資料夾：${path}`,
  savesHere: (others: readonly string[]) => `與${others.map((n) => `「${n}」`).join("、")}共用遊戲資料夾，存檔隨此實例匯入`,
  savesElsewhere: (owner: string) => `存檔隨「${owner}」匯入，此實例不複製存檔`,
  latest: (snapshot: boolean, version: string) => `此安裝設定使用${snapshot ? "最新快照" : "最新版本"}，將依目前的 ${version} 匯入`,
  keepProfiles: `匯入將複製遊戲資料夾中的檔案，${official}中的安裝設定與原檔案保持不變。`,

  memory: (mb: number) => formatMemory(mb),
  resolution: (width: number, height: number) => `${width} × ${height}`,
  fullscreen: (on: boolean) => (on ? "開啟" : "關閉"),

  footNote: (launcher: string, mcVersion: string, loader: string) => `${launcher} · ${mcVersion} · ${loader}`,
  back: "返回",
  submit: "匯入為新實例",
  batchFootNote: (launchers: readonly string[]) => launchers.join("、"),
  submitMany: (n: number) => `匯入為 ${n} 個實例`,
  started: (name: string) => `已開始匯入「${name}」`,
  startedMany: (n: number) => `已開始匯入 ${n} 個實例`,
  startedBody: "進度請見下載任務",
  offline: "無網路連線",
  offlineBody: "匯入需要下載遊戲主程式與載入器。請在網路恢復後匯入",
} satisfies Copy<typeof zh.IMPORT_LAUNCHER_COPY>;
