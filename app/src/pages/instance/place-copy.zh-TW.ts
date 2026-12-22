// 放進實例對話方塊（資源包、光影與資料包）的繁體中文譯表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./place-copy.zh-CN";

export const PLACE_COPY = {
  target: "新增至",
  modsTitle: (_count) => "新增模組",
  noModTargets: "目前沒有可新增模組的實例。請先安裝含模組載入器的實例。",
  resourcePacksTitle: (_count) => "新增資源包",
  shadersTitle: (_count) => "新增光影",
  packsTitle: "新增資源包與光影",
  dataPacksTitle: (_count) => "新增資料包",
  resourcePackOne: (name) => `將新增資源包「${name}」。`,
  shaderOne: (name) => `將新增光影「${name}」。`,
  dataPackOne: (name) => `將新增資料包「${name}」。`,
  filesLabel: "要新增的檔案",
  resourcePackTag: "資源包",
  shaderTag: "光影",
  world: "存檔",
  worldsLoading: "正在讀取存檔",
  noWorlds: "此實例尚無存檔。資料包需要放入存檔。",
  noWorldsReason: "此實例尚無存檔",
  add: "新增",
  cancel: "取消",
} satisfies Copy<typeof zh.PLACE_COPY>;
