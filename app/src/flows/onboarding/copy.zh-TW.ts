// 首次启动向导文案的繁体中文译表（台湾用语），与 copy.zh-CN.ts 同形。

import { joinMixed } from "../../copy/common";
import { SETTINGS_SECTION_LABEL } from "../../copy/common.zh-TW";
import { dataWriterName, newerVersionToInstall } from "../../copy/data-format";
import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const WIZARD_LABEL = "首次啟動設定" satisfies Copy<typeof zh.WIZARD_LABEL>;

export const STEP_COPY = {
  gameDir: {
    name: "遊戲目錄",
    title: "遊戲檔案的存放位置",
    desc: "版本、存檔與模組都儲存在此目錄中。可隨時在設定中變更，也可新增更多資料夾。",
  },
  java: {
    name: "Java",
    title: "檢視本機的 Java",
    desc: `不同遊戲版本需要不同的 Java。${APP_NAME_ZH_TW}將依版本自動選擇，缺少的版本可自動下載。`,
  },
  account: {
    name: "帳號",
    title: "進入遊戲使用的帳號",
    desc: "正版玩家使用 Microsoft 帳號。如只遊玩單人遊戲或離線伺服器，可先建立離線帳號。",
  },
  download: {
    name: "下載",
    title: "如何處理受限的 CurseForge 檔案",
    desc: `CurseForge 上部分作者不允許啟動器下載自己的檔案。預設會在遇到這類檔案時列出清單，需到網頁手動下載。也可由${APP_NAME_ZH_TW}直接下載。之後可在「設定 > ${SETTINGS_SECTION_LABEL.download}」中變更。`,
  },
  appearance: {
    name: "外觀",
    title: "選擇外觀",
    desc: `可隨時在「設定 > ${SETTINGS_SECTION_LABEL.appearance}」中變更。`,
  },
} satisfies Copy<typeof zh.STEP_COPY>;

export const stepCounter = ((n, total) => `第 ${n} 步，共 ${total} 步`) satisfies Copy<typeof zh.stepCounter>;

export const FOOTER_COPY = {
  back: "上一步",
  skip: "略過",
  next: "下一步",
  startNow: "直接開始",
  finish: "開始使用",
  preparing: "正在準備…",
  skippedTag: "已略過",
  stepsLabel: "精靈步驟",
  finishFailed: "無法儲存首次設定",
} satisfies Copy<typeof zh.FOOTER_COPY>;

export const LANGUAGE_COPY = {
  label: "介面語言",
  saveFailed: "無法儲存「介面語言」",
  pending: "變更將在重新載入介面後生效",
  reload: "重新載入",
  blocked: {
    tasks: "下載任務進行中，暫時無法重新載入",
    game: "遊戲執行中，暫時無法重新載入",
    update: `${APP_NAME_ZH_TW}更新進行中，暫時無法重新載入`,
  },
} satisfies Copy<typeof zh.LANGUAGE_COPY>;

export const DIR_COPY = {
  field: "遊戲目錄",
  browse: "瀏覽",
  useDefault: "使用預設位置",
  autoCreate: "目錄不存在時將自動建立",
  hasFiles: "此目錄中已有遊戲檔案，將直接沿用。原有存檔與模組不會被更動。",
  othersTitle: "已找到其他啟動器的資料夾",
  othersDesc: "新增後只記錄這些資料夾，目前的遊戲目錄不變。如需遊玩這些資料夾中的實例，請在實例庫中切換。存檔與模組不會被移動或變更。",
  othersCount: (picked, total) => `${picked}/${total}`,
  none: "找不到其他啟動器的資料夾。之後可在設定中手動新增。",
  empty: "遊戲目錄不能為空",
  bang: "路徑中不能包含「!」，否則 Java 無法讀取該位置的遊戲檔案",
  dataTooNew: (writer) =>
    joinMixed("此資料夾曾由", dataWriterName(writer), "使用，此版本無法讀取資料夾中的實例。請更換資料夾，或安裝", newerVersionToInstall(writer), "後重試。"),
  dataFormatUnreadable: (reason) => `無法解析此資料夾中的資料格式記錄（${reason}）。請更換資料夾。`,
  pickFailed: "無法開啟選擇資料夾的對話方塊",
  settingsFailed: "無法讀取預設遊戲目錄",
  discoverFailed: "無法偵測其他啟動器的資料夾",
  retry: "重試",
} satisfies Copy<typeof zh.DIR_COPY>;

export const JAVA_STEP_COPY = {
  scanning: "正在尋找本機的 Java…",
  runtime: (major) => `Java ${major}`,
  vendor: (vendor, version) => `${vendor} ${version}`,
  bits64: "64 位元",
  bits32: "32 位元",
  incomplete: "不完整",
  more: (n) => `另有 ${n} 個`,
  emptyTitle: "在本機找不到 Java",
  emptyBody: "請開啟下方的自動下載，首次啟動遊戲時將下載相符的版本。",
  autoDownload: "自動下載 Java",
  autoDownloadDesc: "啟動時若缺少相符的執行環境，將自動下載對應版本",
  failed: "尋找 Java 時發生錯誤",
  retry: "重試",
  saveFailed: "無法儲存「自動下載 Java」",
} satisfies Copy<typeof zh.JAVA_STEP_COPY>;

export const ACCOUNT_STEP_COPY = {
  added: "已新增",
  addOther: "新增其他帳號",
  offlineReason: "連上網路後才能登入",
  loginFailed: "無法開啟登入對話方塊",
} satisfies Copy<typeof zh.ACCOUNT_STEP_COPY>;

export const LOGIN_OPTION_COPY = {
  microsoft: { name: "Microsoft 帳號", desc: "正版驗證，可進入所有線上伺服器" },
  offline: { name: "離線帳號", desc: "無需連網，適用於單人遊戲與離線伺服器" },
  authlib: { name: "外置登入", desc: "LittleSkin 等第三方驗證伺服器" },
} satisfies Copy<typeof zh.LOGIN_OPTION_COPY>;

export const DOWNLOAD_STEP_COPY = {
  restricted: "自動下載受限的 CurseForge 檔案",
  restrictedDesc: `${APP_NAME_ZH_TW}將依檔案編號產生網址直接下載。仍無法下載的檔案，請到 CurseForge 網頁手動下載。`,
  saveFailed: "無法儲存「自動下載受限的 CurseForge 檔案」",
} satisfies Copy<typeof zh.DOWNLOAD_STEP_COPY>;

export const APPEARANCE_STEP_COPY = {
  mode: "明暗",
  accent: "強調色",
  petals: "飄落花瓣",
  petalsDesc: "首頁背景有少量像素花瓣緩慢飄落",
  saveFailed: (name) => `無法儲存「${name}」`,
} satisfies Copy<typeof zh.APPEARANCE_STEP_COPY>;
