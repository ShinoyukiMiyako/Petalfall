// 前置没有照办的说明（繁体中文）。出处与用途的说明见 dep-notes.zh-CN.ts。

import type { Copy } from "../lib/i18n";
import type * as zh from "./dep-notes.zh-CN";

export const DEP_NOTE_COPY = {
  unnamed: "未標明專案的前置",
  missingProjectId: (file) => `${file} 的一項必要前置未提供專案 ID，無法自動解析`,
  pinnedGone: (project, version) => `前置 ${project} 指定的版本 ${version} 在平台上已不存在，未加入計畫`,
  noCompatibleVersion: (project) => `前置 ${project} 沒有與此實例相容的版本，未加入計畫`,
  projectGone: (project) => `前置 ${project} 在平台上已不存在，未加入計畫`,
  heldBack: (project, file) => `前置 ${project} 已依更新設定保留現有版本，未更換為 ${file} 指定的版本`,
  pinOlderThanInstalled: (project, file) => `前置 ${project} 已保留現有的較新版本，未更換為 ${file} 指定的舊版本`,
  keptExisting: (project, file) => `前置 ${project} 的現有版本無法與 ${file} 指定的版本比較新舊，已保留現有版本`,
  pinIncompatible: (project, file) => `${file} 指定的前置 ${project} 版本與此實例不相容，已改用相容的版本`,
  optional: "有一項選用前置未標明專案，未自動安裝，需要時請手動新增",
  incompatible: (file, project) => `${file} 宣告與 ${project} 不相容，未做任何處理`,
  embedded: (file, project) => `內嵌前置 ${project} 已包含在 ${file} 內，不需另外安裝`,
  tool: (project) => `工具類關聯 ${project} 未自動安裝`,
  requirerChanged: (mod) => `${mod} 在補裝前已更換版本或已移除，未安裝它缺少的前置`,
} satisfies Copy<typeof zh.DEP_NOTE_COPY>;
