// 启动前整合包检查、门禁拦截、自动跟随确认、平台链接订阅与安全列表文案的繁体中文译表。
// 自动跟随确认页、链接订阅与启动前确认卡不暗示整合包经过审核，不写「已審核」「已驗證」「安全」「審核通過」。

import type { Platform } from "../domain/types";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./pack-follow.zh-CN";
import { PLATFORM_NAME } from "./platform-name";

export const PACK_CHECK_COPY = {
  title: "檢查整合包",
  checking: "正在檢查整合包…",
  shortStatus: "啟動前檢查中",
  skip: "略過檢查",
  skipAndLaunch: "略過檢查直接啟動",
  skipInstance: (name: string) => `略過檢查並啟動「${name}」`,
  cancel: "取消",
  cancelInstance: (name: string) => `取消「${name}」的啟動前檢查`,
  busyReason: "正在檢查整合包，完成後才能啟動",
  hintLabel: "整合包提示",
} satisfies Copy<typeof zh.PACK_CHECK_COPY>;

const LAUNCH_ANYWAY = "仍使用現有檔案啟動";

export const PACK_GATE_COPY = {
  confirmReason: {
    newDependency: (title: string, createdAt: string | null, downloads: string) =>
      createdAt === null ? `新增前置專案「${title}」（總下載次數 ${downloads}）` : `新增前置專案「${title}」（建立於 ${createdAt}，總下載次數 ${downloads}）`,
    newUploader: "此版本由新的上傳者發布",
  },
  confirm: {
    title: "確認整合包更新",
    subtitle: (version: string) => `發現新版本 ${version}，啟動前需要確認`,
    updateSubtitle: (version: string) => `發現新版本 ${version}，更新前需要確認`,
    reasonsTitle: "以下內容需要確認",
    summaryTitle: "變更摘要",
    authoredNote: "名稱、版本號碼與檔案名稱由整合包作者提供",
    trustNote: "整合包內附的檔案由作者提供，可在此電腦上執行任意程式。請只在信任作者時更新。",
    updateAndLaunch: "更新並啟動",
    update: "更新",
    launchCurrent: "使用目前版本啟動",
    cancel: "取消",
  },
  notice: {
    unreachableTitle: (platform: Platform) => `無法連線到 ${PLATFORM_NAME[platform]}`,
    unreachableBody: {
      key_unusable: (platform: Platform, version: string) => `未能連線到 ${PLATFORM_NAME[platform]}，更新${APP_NAME_ZH_TW}後可能恢復。已使用目前版本 ${version} 啟動`,
      rate_limited: (platform: Platform, version: string) => `${PLATFORM_NAME[platform]} 請求過於頻繁，已使用目前版本 ${version} 啟動`,
      server_error: (platform: Platform, version: string) => `${PLATFORM_NAME[platform]} 服務暫時無法使用，已使用目前版本 ${version} 啟動`,
      incomplete: (platform: Platform, version: string) => `未能完整讀取 ${PLATFORM_NAME[platform]} 的版本資訊，已使用目前版本 ${version} 啟動`,
      network: (version: string) => `網路連線逾時或中斷，已使用目前版本 ${version} 啟動`,
    },
    notVerifiedTitle: "未能核對新版本內容",
    notVerifiedBody: (version: string) => `已使用目前版本 ${version} 啟動`,
    updatesPausedTitle: "整合包更新已暫停",
    updatesPausedBody: {
      auto: "啟動前的自動更新已暫停，本次使用目前版本啟動",
      apply: "整合包更新已暫停，本次使用目前版本啟動",
      source: "此來源的整合包更新已暫停，本次使用目前版本啟動",
    },
    deferredTitle: "已延後整合包自動更新",
    deferredBody: (version: string, applyAfter: string) => `新版本 ${version} 將在 ${applyAfter} 後自動套用，本次使用目前版本啟動`,
    contentChangedTitle: "目前版本發布後內容已被變更",
    contentChangedBody: (version: string) => `平台上的 ${version} 與匯入時不一致，本次使用目前版本啟動`,
    ownershipChangedTitle: "整合包歸屬已變更",
    ownershipChangedBody: "跟隨層級已降為「提示」，本次使用目前版本啟動。如需繼續自動更新，請在實例頁重新確認",
    takedownAcknowledgedHint: (untilDate: string) => `目前版本已由平台下架，${untilDate} 前不再提示`,
  },
  updateFailed: {
    title: (name: string) => `「${name}」整合包更新失敗`,
    retry: "重試",
    launchCurrent: "使用目前版本啟動",
    viewDetail: "檢視詳細資訊",
  },
  rollbackFailed: {
    title: (name: string) => `「${name}」整合包回復失敗`,
    viewDetail: "檢視詳細資訊",
  },
  takedown: {
    title: "目前版本已由平台下架",
    bodyUnused: (version: string) => `版本 ${version} 已由平台下架，原因可能是作者刪除，也可能是其中帶有惡意程式碼。尚未使用此版本啟動過遊戲。`,
    bodyLaunched: (version: string) =>
      `曾使用的版本 ${version} 已由平台下架，原因可能是作者刪除，也可能是其中帶有惡意程式碼。為求穩妥，請變更 Microsoft 帳號的密碼並登出所有裝置，檢查其他常用帳號，並使用防毒軟體完整掃描此電腦。`,
    openAccountSecurity: "開啟 Microsoft 帳號安全性設定",
    rollBack: "回到上一版",
    useLatest: (version: string) => `改用 ${version}`,
    useOlder: (version: string) => `改用較早版本 ${version}`,
    launchAnyway: LAUNCH_ANYWAY,
    launchAnywayNote: `選擇「${LAUNCH_ANYWAY}」後，7 天內不再提示`,
    cancel: "取消",
  },
  blocked: {
    title: "已阻止啟動此實例",
    cause: {
      revoked_project: "此整合包已在安全清單中列為撤銷，無法啟動。",
      revoked_version: "此整合包的目前版本已在安全清單中列為撤銷，無法啟動。",
      revoked_file: (path: string) => `整合包中的檔案 ${path} 已在安全清單中列為撤銷，無法啟動。`,
      platform_malware: "平台已將此整合包的目前版本標記為惡意程式碼，無法啟動。",
    },
    safetyAdvice: "如曾使用此版本啟動過遊戲，請變更 Microsoft 帳號的密碼並登出所有裝置，檢查其他常用帳號，並使用防毒軟體完整掃描此電腦。",
    openAccountSecurity: "開啟 Microsoft 帳號安全性設定",
    rollBack: "回到上一版",
    detach: "停用整合包的模組後轉為一般實例",
    cancel: "取消",
  },
  detached: {
    title: "已轉為一般實例",
    body: (disabled: number) =>
      disabled > 0 ? `已停用 ${disabled} 個受管理的模組，整合包記錄已移至備份位置` : "已取消跟隨整合包，整合包記錄已移至備份位置",
  },
  actionError: {
    acknowledgeTakedown: "無法記錄下架確認",
    detach: "無法轉為一般實例",
    openAccountSecurity: "無法開啟 Microsoft 帳號安全性設定",
  },
} satisfies Copy<typeof zh.PACK_GATE_COPY>;

export const AUTO_FOLLOW_COPY = {
  dialogTitle: "開啟遊戲啟動前的自動更新",
  authoredNote: "以下名稱、作者與版本號碼由平台專案頁提供",
  loading: "正在讀取整合包資訊…",
  loadFailed: "無法讀取自動更新預覽",
  retry: "重試",
  staleNotice: "此整合包的資訊已有變動，並已重新讀取。請重新核對後再確認。",
  kvPlatform: "來源平台",
  kvProjectId: "專案 ID",
  kvAuthor: "作者",
  kvMembers: "團隊成員",
  kvOrganization: "所屬組織",
  kvCreatedAt: "建立日期",
  kvDownloads: "下載次數",
  kvPageUrl: "完整網址",
  kvLine: "版本線",
  kvCurrentVersion: "目前版本",
  kvTargetVersion: "目標版本",
  kvFiles: "檔案組成",
  filesSummary: (platformFiles: number, bundledFiles: number) => `平台檔案 ${platformFiles} 個 · 整合包內附 ${bundledFiles} 個`,
  unlistedNote: "此專案目前在平台上未公開列出",
  askFirstTitle: "自動更新時仍會先詢問的內容",
  riskExecution:
    "開啟後，這個整合包的發布者今後在該平台上發布的新版本，會在啟動遊戲前自動安裝，相當於允許發布者在這台電腦上執行任意程式；發布者的平台帳號遭盜用時，盜用者同樣可以做到。請只為信任的整合包開啟。",
  riskServer:
    "伺服器若不是由這個整合包的作者營運，可能尚未跟著升級，自動更新後可能無法進入伺服器。遇到這種情況，請保持「提示」。",
  delay24hLabel: "新版本發布滿 24 小時後再自動套用",
  delay24hHint: "開啟後，新版本需發布滿 24 小時才會在啟動前自動更新",
  confirm: "開啟自動更新",
  cancel: "取消",
  enabledToast: "已開啟遊戲啟動前的自動更新",
  enableFailed: "無法開啟自動更新",
  suspendedError: "目前已暫停自動更新，無法開啟",

  followAutoHint: "啟動遊戲前自動檢查並套用同一版本線的新版本",
  delay24hToggle: "新版本發布滿 24 小時再自動套用",
  delaySaveFailed: "無法儲存延後更新設定",
  resumeAuto: "恢復自動更新",

  copyVersionLink: "複製此版本的連結",
  copiedLink: "已複製此版本的連結",
  copiedLinkNoHash: "已複製連結。此版本未記錄整合包雜湊值，連結不含核對資訊",
  copyLinkFailed: "無法產生版本連結",

  followAfterTitle: (name: string) => `「${name}」已安裝完成`,
  followAfterBody: "請確認是否為此實例開啟遊戲啟動前的自動更新",
  followAfterAction: "前往確認",
} satisfies Copy<typeof zh.AUTO_FOLLOW_COPY>;

export const PACK_LINK_COPY = {
  entryButton: "訂閱整合包",
  dialogTitle: "訂閱整合包",
  dialogDesc: "貼上 Modrinth 或 CurseForge 的整合包專案頁或版本頁連結，或服主提供的伺服器整合包訂閱連結（以 #petalfall-key= 結尾），預覽核對後安裝或跟隨。",
  inputLabel: "整合包連結",
  inputPlaceholder: "https://modrinth.com/…、https://www.curseforge.com/… 或 …#petalfall-key=…",
  submit: "解析連結",
  resolving: "正在解析連結…",
  cancel: "取消",

  error: {
    not_url: "請輸入有效的連結",
    not_https: "只支援 HTTPS 連結",
    unknown_host:
      "只支援 Modrinth 與 CurseForge 的整合包連結，以及末尾帶有 #petalfall-key=… 的伺服器整合包訂閱連結。服主提供的連結缺少這一段時，請向服主索取完整連結",
    not_modpack: "此連結不是整合包頁面",
    unrecognized: "無法辨識此整合包連結",
    bad_pack_hash: "連結中的整合包雜湊值格式無效",
    signed_subscription: `此連結需要較新版本的${APP_NAME_ZH_TW}`,
  },
  resolveFailed: "無法解析整合包連結",

  existingTitle: "已有來自同一整合包的實例",
  existingBody: (name: string) => `實例「${name}」已關聯此整合包。請選擇讓現有實例跟隨，或另建新實例。`,
  existingMultiBody: (count: number) => `已有 ${count} 個實例關聯此整合包。請選擇要跟隨的現有實例，或另建新實例。`,
  existingSelectLabel: "選擇現有實例",
  followExisting: "讓現有實例跟隨",
  createNew: "另建一個",

  factsTitle: "訂閱核對資訊",
  kvProjectId: "專案 ID",
  kvCreatedAt: "建立日期",
  kvDownloads: "下載次數",
  kvAuthor: "作者",
  kvMembers: "團隊成員",
  kvOrganization: "所屬組織",
  kvFullUrl: "完整網址",
  kvVersion: "指定版本",
  slugNotice: "此連結的專案 ID 由短名稱解析而來，請與服主核對下方資訊是否一致。",
  hashMismatchTitle: "此版本發布後內容已被變更",
  hashMismatchBody: "連結中的整合包雜湊值與平台目前提供的檔案不一致，已停止安裝。請向提供連結的人重新核對。",
  hashPendingNote: "此連結附帶整合包雜湊值，將在下載整合包後核對。",
  hashPendingExistingNote:
    "此連結附帶整合包雜湊值的開頭部分，讀取更新計畫時將與平台提供的雜湊值核對。如需在下載後嚴格核對完整的雜湊值，請選擇「另建一個」。",
  requestedHashPending: (hash: string) => `來自訂閱連結的整合包雜湊值開頭：${hash}（檢視更新計畫時將核對）`,
  requestedHashMismatchBody: "連結中的整合包雜湊值與平台目前提供的檔案不一致，已停止此版本的就地更新。請向提供連結的人重新核對。",
  planHashUnverifiableTitle: "無法在更新前核對連結中的整合包雜湊值",
  planHashUnverifiableBody: (hash: string) =>
    `此連結要求核對整合包雜湊值的開頭 ${hash}，但平台在產生更新計畫時未提供 SHA-512。如需在下載後自動核對，請改用「另建一個」匯入新實例。`,
  subscribedVersionLoading: "正在讀取連結指定的版本資訊…",
  subscribedVersionMissing: "版本清單中找不到連結指定的版本，無法依原連結核對並安裝。如需安裝其他版本，請在上方手動選擇。",
  followAutoNote: "安裝完成後，將詢問是否開啟遊戲啟動前的自動更新。",
  followPromptNote: "將安裝連結指定的版本，跟隨層級設為「提示」。",
} satisfies Copy<typeof zh.PACK_LINK_COPY>;

export const REVOCATION_COPY = {
  label: "安全清單",
  updatedAt: (date: string) => `安全清單更新於 ${date}`,
  notFetched: "安全清單尚未取得",
  serial: (serial: number) => `編號 ${serial}`,
  loadFailed: "無法讀取安全清單狀態",
} satisfies Copy<typeof zh.REVOCATION_COPY>;
