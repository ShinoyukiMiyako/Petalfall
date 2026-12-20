// 各处共用的基础文案的繁体中文（台湾）译表。

import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./common.zh-CN";

export const BOOT_FAILURE_COPY = {
  unsupported: {
    title: "需要更新 WebView2 執行階段",
    body: `目前的 Microsoft Edge WebView2 執行階段版本過舊，缺少介面所需的樣式功能。請更新後重新開啟${APP_NAME_ZH_TW}。`,
    missing: (features: readonly string[]) => `WebView2 執行階段不支援：${features.join("、")}`,
  },
  failed: {
    title: `${APP_NAME_ZH_TW}無法啟動`,
    body: "啟動時發生錯誤，錯誤訊息見下方。問題反覆出現時，請回報問題並附上錯誤訊息。",
  },
} satisfies Copy<typeof zh.BOOT_FAILURE_COPY>;

export const SLOW_LOADING_HINT = "比平時慢一些，仍在載入…" satisfies Copy<typeof zh.SLOW_LOADING_HINT>;

export const ERROR_SCREEN_ACTIONS = {
  reload: "重新載入",
  copy: "複製錯誤訊息",
  copied: "已複製",
} satisfies Copy<typeof zh.ERROR_SCREEN_ACTIONS>;

export const PAGE_LABEL = {
  home: "首頁",
  library: "實例庫",
  instance: "實例",
  discover: "探索",
  resources: "資源庫",
  tasks: "下載任務",
  accounts: "帳號",
  settings: "設定",
} satisfies Copy<typeof zh.PAGE_LABEL>;

export const INSTANCE_TAB_LABEL = {
  overview: "總覽",
  mods: "模組",
  resources: "資源",
  settings: "設定",
  logs: "記錄檔與歷史",
  crash: "崩潰診斷",
  extensions: "擴充功能",
} satisfies Copy<typeof zh.INSTANCE_TAB_LABEL>;

export const SETTINGS_SECTION_LABEL = {
  general: "一般",
  download: "下載",
  java: "Java",
  game: "遊戲",
  storage: "儲存與目錄",
  appearance: "外觀",
  about: "關於",
  plugins: "外掛",
} satisfies Copy<typeof zh.SETTINGS_SECTION_LABEL>;

export const RELEASE_CHANNEL_LABEL = {
  stable: "正式版",
  beta: "測試版",
  preview: "預覽版",
} satisfies Copy<typeof zh.RELEASE_CHANNEL_LABEL>;

export const VANILLA_NAME = "原版" satisfies Copy<typeof zh.VANILLA_NAME>;

export const OFFICIAL_LAUNCHER_NAME = "Minecraft 啟動器" satisfies Copy<typeof zh.OFFICIAL_LAUNCHER_NAME>;

export const UNKNOWN_MOD_VERSION = "未知" satisfies Copy<typeof zh.UNKNOWN_MOD_VERSION>;

export const FOREIGN_SETTING_FIELD_LABEL = {
  isolation: "版本隔離",
  memory_mb: "最大記憶體",
  java: "Java",
  jvm_args: "JVM 參數",
  resolution: "視窗大小",
  fullscreen: "全螢幕",
  description: "簡介",
} satisfies Copy<typeof zh.FOREIGN_SETTING_FIELD_LABEL>;

export const COVER_LABEL = {
  cherry_planks: "櫻花木材",
  cherry_leaves: "櫻花木樹葉",
  grass_block: "草地",
  moss_block: "苔蘚方塊",
  honeycomb_block: "蜂巢塊",
  amethyst_block: "紫水晶方塊",
  copper_block: "銅方塊",
  prismarine_bricks: "海磷石磚",
  deepslate_tiles: "深板岩磚瓦",
  purpur_block: "紫珀方塊",
  mossy_cobblestone: "青苔鵝卵石",
  red_wool: "紅色羊毛",
  blue_ice: "藍冰",
  oxidized_copper: "氧化的銅方塊",
  netherrack: "地獄石",
  end_stone_bricks: "終界石磚",
} satisfies Copy<typeof zh.COVER_LABEL>;

export const INSTANCE_NAME_ERROR = {
  empty: "請輸入實例名稱",
  too_long: "名稱最多 32 個字",
  illegal_char: '名稱中不能包含 \\ / : * ? " < > | 這些字元',
  reserved: "Windows 不允許以此名稱作為資料夾名稱",
  leading_dot: "名稱不能以 . 開頭",
  duplicate: "已有同名實例，請使用其他名稱",
} satisfies Copy<typeof zh.INSTANCE_NAME_ERROR>;

export const INSTANCE_NAME_UNREADABLE = {
  error: (char: string) => `此電腦上的 Java 無法讀取「${char}」，請更換此字元`,
  note: (char: string) => `Java 無法讀取「${char}」，開啟版本隔離後將無法啟動`,
  unsure: (char: string) => `Java 無法讀取「${char}」，實例可能無法啟動`,
} satisfies Copy<typeof zh.INSTANCE_NAME_UNREADABLE>;

export const OFFLINE_NAME_COPY = {
  hint: "建議使用 3 到 16 個英文字母、數字或底線，進入伺服器時將顯示此名稱",
  empty: "請輸入使用者名稱",
  tooLong: "最多 16 個字元",
  quote: "不能包含雙引號",
  duplicate: "已有同名帳號",
  spaceOrNonAscii: "含有空格或非 ASCII 字元，Minecraft 1.20.2 與 1.20.3 將無法進入存檔與伺服器",
  nonStandard: "含有英文字母、數字與底線以外的符號，部分伺服器可能不接受",
  tooShort: "少於 3 個字元，多數伺服器將拒絕此名稱",
  ok: "可以使用",
  submit: "新增並設為目前帳號",
} satisfies Copy<typeof zh.OFFLINE_NAME_COPY>;

export const REINSTALL_LOADER_LABEL = "重新安裝載入器" satisfies Copy<typeof zh.REINSTALL_LOADER_LABEL>;
export const LOADER_LIBRARY_MISSING_REASON = `載入器附帶的檔案遺失或已損毀，只能由載入器安裝程式產生，需要${REINSTALL_LOADER_LABEL}` satisfies Copy<typeof zh.LOADER_LIBRARY_MISSING_REASON>;
