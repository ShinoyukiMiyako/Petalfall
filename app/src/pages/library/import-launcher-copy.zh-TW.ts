// 「从其他启动器导入」弹窗文案的繁体中文译表。

import { FOREIGN_LAUNCHER_LABEL } from "../../copy/common";
import { formatBytes, formatCount, formatMemory } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./import-launcher-copy.zh-CN";

const { prism, multimc, modrinth_app: modrinthApp, curseforge } = FOREIGN_LAUNCHER_LABEL;

export const IMPORT_LAUNCHER_COPY = {
  title: "從其他啟動器匯入",

  pickFolder: "選擇資料夾…",
  pickFailed: "無法開啟選擇資料夾的對話方塊",
  readingFolder: (path: string) => `正在讀取 ${path}…`,
  folderEmpty: "此資料夾中沒有實例",
  scanningLabel: "正在尋找其他啟動器的實例",
  retry: "重試",
  emptyTitle: "沒有可匯入的實例",
  emptyBody: `在預設位置找不到 ${prism}、${multimc}、${modrinthApp} 或 ${curseforge} 的實例。請選擇啟動器或實例所在的資料夾。`,
  instancesLabel: (launcher: string) => `${launcher} 中的實例`,
  instanceMeta: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
  partialTag: "部分元件不匯入",
  /** 原因自己就是完整的一句（「無法解析」之类），不再加前缀。 */
  broken: (reason: string) => reason,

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

  memory: (mb: number) => formatMemory(mb),
  resolution: (width: number, height: number) => `${width} × ${height}`,
  fullscreen: (on: boolean) => (on ? "開啟" : "關閉"),

  footNote: (launcher: string, mcVersion: string, loader: string) => `${launcher} · ${mcVersion} · ${loader}`,
  back: "返回",
  submit: "匯入為新實例",
  started: (name: string) => `已開始匯入「${name}」`,
  startedBody: "進度請見下載任務",
  offline: "無網路連線",
  offlineBody: "匯入需要下載遊戲主程式與載入器。請在網路恢復後匯入",
} satisfies Copy<typeof zh.IMPORT_LAUNCHER_COPY>;
