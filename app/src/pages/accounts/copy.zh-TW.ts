// 账户页文案的繁体中文译表。社区准则用游戏官方繁体译文的叫法。

import { APP_NAME_ZH_TW } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const ACCOUNTS_COPY = {
  title: "帳號",
  subtitle: (count, current) => `${count} 個帳號 · 啟動遊戲時使用「${current}」`,
  subtitleNone: "目前沒有可用的帳號",

  addOther: "新增其他帳號",
  addMicrosoft: "新增 Microsoft 帳號",
  menuOffline: "離線帳號",
  menuAuthlib: "外置登入",

  currentTag: "目前帳號",
  addedAgo: (relative) => `新增於 ${relative}`,
  verifiedSuffix: "正版已驗證",
  reloginSuffix: "需要重新登入",
  copyUuid: "複製 UUID",
  kvMethod: "驗證方式",
  kvLastVerified: "上次驗證",
  kvAdded: "新增日期",
  method: {
    microsoft: "Microsoft 帳號登入",
    authlib: (server) => `${server} 的 Yggdrasil 驗證`,
    offline: "不經過驗證，僅用於單人遊戲與離線伺服器",
  },
  refresh: "重新整理帳號資訊",
  relogin: "重新登入",
  refreshed: "帳號資訊已更新",
  deleteAccount: "刪除帳號",
  setCurrent: "設為目前帳號",
  moreActions: (name) => `${name} 的更多動作`,

  allAccounts: "全部帳號",
  count: (count) => `${count} 個`,
  inUse: "使用中",
  expiredTag: "需要重新登入",
  switchTo: "切換至此帳號",

  addCard: "新增帳號",
  addOptions: {
    microsoft: { name: "Microsoft 帳號", description: "正版驗證，可進入所有線上伺服器" },
    offline: { name: "離線帳號", description: "無需連網，適用於單人遊戲與離線伺服器" },
    authlib: { name: "外置登入", description: "LittleSkin 等第三方驗證伺服器" },
  },

  empty: {
    title: "尚無帳號",
    body: "啟動遊戲需要一個帳號。正版玩家請新增 Microsoft 帳號，單人遊戲或離線伺服器可使用離線帳號。",
    addOffline: "新增離線帳號",
    addAuthlib: "新增外置登入帳號",
  },

  retry: "重試",

  offline: {
    title: "無網路連線",
    body: "新增 Microsoft 帳號、外置登入、重新整理帳號資訊與更換皮膚需要連上網路。離線帳號仍可正常使用。",
    needsNetwork: "連上網路後才能登入",
  },
} satisfies Copy<typeof zh.ACCOUNTS_COPY>;

export const SKIN_COPY = {
  entry: "皮膚與披風",
  title: "皮膚與披風",
  current: "目前皮膚",
  next: "新皮膚",
  pick: "選擇圖片",
  nextEmpty: "拖入皮膚圖片，或選擇圖片",
  pickHint: "支援 64x64 或 64x32 的 PNG 圖片",
  model: "體型",
  wide: "寬手臂（Steve）",
  slim: "細手臂（Alex）",
  slimNeedsModern: "64x32 的舊格式皮膚只支援寬手臂",
  notAllowed: (server) => `${server} 不允許從${APP_NAME_ZH_TW}上傳皮膚，請在該伺服器的網站上更換`,
  notAllowedReason: (server) => `${server} 不允許從${APP_NAME_ZH_TW}上傳皮膚`,
  checking: "正在確認伺服器是否允許上傳…",
  optionsFailed: "無法確認伺服器是否允許上傳皮膚",
  retry: "重試",
  noticeMicrosoft: "上傳的圖片將傳送至 Mojang 的伺服器，所有玩家都能看到。請僅上傳有權使用的圖片，並遵守 Minecraft 社群準則。",
  noticeAuthlib: (server) =>
    `上傳的圖片將傳送至 ${server}，所有玩家都能看到。請僅上傳有權使用的圖片，並遵守 Minecraft 社群準則。部分皮膚站上傳時將扣除積分，圖片也將存入該站的衣櫃。`,
  upload: "上傳皮膚",
  close: "關閉",
  noDraft: "請先選擇圖片",
  busy: "正在更換皮膚…",
  needsNetwork: "連上網路後才能更換皮膚",
  cooldown: (seconds) => `請求過於頻繁，請在 ${seconds} 秒後重試`,
  reset: "還原預設皮膚",
  resetConfirm: { title: "還原預設皮膚？", body: "此帳號的皮膚將還原為預設皮膚。所有玩家都將看到這項變更。", confirmLabel: "還原預設" },
  changed: { title: "皮膚已更換", body: "在遊戲中重新進入世界或伺服器後，才會顯示新皮膚" },
  resetDone: { title: "已還原預設皮膚", body: "在遊戲中重新進入世界或伺服器後，才會顯示預設皮膚" },
  revert: "換回上一張",
  revertToDefault: "還原預設",
  revertFailed: "無法換回上一張皮膚",
  accountRemoved: (name) => `伺服器上的更換已生效。帳號 ${name} 已在更換期間刪除`,
  stale: { title: "新皮膚可能稍後才會顯示", body: "伺服器已接受此次更換，但讀回的遊戲個人檔案仍是先前的皮膚。請稍後重新整理帳號資訊" },
  pickDialogFailed: "無法開啟選擇圖片的對話方塊",
  prepareFailed: "無法讀取皮膚圖片",
  uploadFailed: "無法更換皮膚",
  resetFailed: "無法還原預設皮膚",
  copyError: "複製錯誤訊息",
  fileError: {
    unreadable: "無法讀取圖片，請確認檔案存在且未被佔用",
    too_large: "圖片超過 1 MB，不是有效的皮膚檔案",
    unsupported_format: "只支援 PNG 圖片",
    bad_size: (width, height) => `圖片尺寸為 ${width}x${height}，皮膚只支援 64x64 或 64x32`,
    decode_failed: "無法解碼圖片，檔案可能已損毀",
  },
} satisfies Copy<typeof zh.SKIN_COPY>;

export const CAPE_COPY = {
  title: "披風",
  instantHint: "選擇後立即生效",
  hide: "不顯示披風",
  unnamed: "未命名的披風",
  current: "目前",
  empty: "此帳號目前沒有披風",
  listFailed: "無法讀取此帳號的披風",
  retry: "重試",
  pick: "選擇圖片",
  pickHint: "請選擇一張 64x32 的 PNG 圖片",
  draftLabel: "新披風",
  upload: "上傳披風",
  clear: "清除披風",
  clearConfirm: { title: "清除披風？", body: "清除後遊戲中將不再顯示披風。", confirmLabel: "清除披風" },
  notAllowed: (server) => `${server} 不允許從${APP_NAME_ZH_TW}上傳披風，請在該伺服器的網站上更換`,
  notAllowedReason: (server) => `${server} 不允許從${APP_NAME_ZH_TW}上傳披風`,
  optionsFailed: "無法確認伺服器是否允許上傳披風",
  noDraft: "請先選擇圖片",
  busy: "正在更換披風…",
  needsNetwork: "連上網路後才能更換披風",
  changed: { title: "披風已更換", body: "在遊戲中重新進入世界或伺服器後，才會顯示新披風" },
  hidden: { title: "已設為不顯示披風", body: "在遊戲中重新進入世界或伺服器後生效" },
  cleared: { title: "披風已清除", body: "在遊戲中重新進入世界或伺服器後生效" },
  stale: { title: "變更可能稍後才會顯示", body: "伺服器已接受此次變更，但讀回的遊戲個人檔案仍是先前的披風。請稍後重新整理帳號資訊" },
  changeFailed: "無法更換披風",
  uploadFailed: "無法上傳披風",
  clearFailed: "無法清除披風",
  prepareFailed: "無法讀取披風圖片",
  copyError: "複製錯誤訊息",
  fileError: {
    unreadable: "無法讀取圖片，請確認檔案存在且未被佔用",
    too_large: "圖片超過 1 MB，不是有效的披風檔案",
    unsupported_format: "只支援 PNG 圖片",
    bad_size: (width, height) => `圖片尺寸為 ${width}x${height}，披風只支援 64x32`,
    decode_failed: "無法解碼圖片，檔案可能已損毀",
  },
} satisfies Copy<typeof zh.CAPE_COPY>;

export const KIND_SHORT = {
  microsoft: "Microsoft",
  authlib: "外置",
  offline: "離線",
} satisfies Copy<typeof zh.KIND_SHORT>;

export const DELETE_COPY = {
  title: (name) => `刪除帳號 ${name}？`,
  base: "將僅移除登入資訊，不影響任何存檔。",
  switchTo: (next) => `刪除後將切換至 ${next}。`,
  switchToPreviousCredential: "刪除後將切換回先前使用的 Microsoft 或外置登入帳號。",
  last: "這是最後一個帳號，刪除後需要再新增帳號才能啟動遊戲。",
  microsoft: "再次使用時需要重新登入。",
  running: "正在執行的遊戲不受影響。",
  body: (sentences) => sentences.join(""),
  confirm: "刪除帳號",
} satisfies Copy<typeof zh.DELETE_COPY>;
