// 账户与登录文案的繁体中文译表。

import { formatElapsed } from "../domain/format";
import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./accounts.zh-CN";

export const ACCOUNT_KIND_COPY = {
  microsoft: "Microsoft 帳號",
  offline: "離線帳號",
  authlib: (server: string) => `外置登入 · ${server}`,
} satisfies Copy<typeof zh.ACCOUNT_KIND_COPY>;

export const SKIN_DIALOG_SHORTCUT = "皮膚與披風…";

// ---------------------------------------------------------------- 登录

export const MICROSOFT_LOGIN_COPY = {
  fetching: "正在從 Microsoft 取得登入代碼…",
  stepOpen: "開啟驗證頁面",
  copyLink: "複製連結",
  openPlain: "開啟網頁，手動輸入代碼",
  stepCode: "輸入下方的代碼",
  copyAndOpen: "複製並開啟網頁",
  waiting: "正在等待瀏覽器中的登入完成…",
  expiresIn: (remainingMs: number) => `${formatElapsed(remainingMs)} 後過期`,
  expired: "代碼已過期",
  reacquire: "重新取得代碼",
  success: (name: string) => `已登入 ${name}`,
  updated: (name: string) => `已更新 ${name} 的登入資訊`,
  setCurrent: "已設為目前帳號",
  done: "完成",
  cancel: "取消",
} satisfies Copy<typeof zh.MICROSOFT_LOGIN_COPY>;

const FINISH_SETUP_FIRST = "請先完成首次啟動精靈，再到設定中填寫或更換。";

export const MICROSOFT_FAILURE_COPY = {
  action: {
    retry: "重試",
    reacquire: "重新取得代碼",
    signInAgain: "重新登入",
    openXbox: "開啟 xbox.com",
    openFamily: "開啟 Microsoft Family Safety",
    openXboxSite: "開啟 Xbox 官方網站",
    openMinecraftSite: "開啟 Minecraft 官方網站",
    useOffline: "改用離線帳號",
    copyError: "複製錯誤訊息",
  },
  unreachable: { title: "無法連線到 Microsoft 登入服務" },
  codeExpired: { title: "代碼已過期", body: "請重新取得代碼後重試。" },
  declined: { title: "授權遭到拒絕", body: "已在瀏覽器中拒絕此次登入。" },
  network: { title: "網路連線失敗", body: "請檢查網路後重試。" },
  noXboxAccount: { title: "尚未建立 Xbox 個人檔案", body: "此 Microsoft 帳號尚未建立 Xbox 個人檔案。請先在瀏覽器中登入一次 xbox.com，然後重試。" },
  childAccount: { title: "未成年帳號需要家長許可", body: "請家庭群組召集人在 Microsoft Family Safety 中將此帳號加入家庭群組，然後重試。" },
  regionUnavailable: { title: "所在地區不支援 Xbox Live", body: "此帳號所在的國家或地區無法使用 Xbox Live 服務。" },
  adultVerification: {
    title: "需要完成成人身分驗證",
    body: (xerr: number | null) => (xerr === null ? "請先在 Xbox 官方網站完成身分驗證，然後重試。" : `請先在 Xbox 官方網站完成身分驗證，然後重試（XErr ${xerr}）。`),
  },
  banned: { title: "此 Xbox 帳號已遭停權", body: "無法使用此帳號登入 Minecraft（XErr 2148916227）。" },
  noMinecraft: { title: "此帳號沒有 Minecraft", body: "找不到 Minecraft Java 版的購買記錄或遊戲個人檔案。如已購買，請先在 Minecraft 官方網站設定個人檔案名稱，然後重試。" },
  serviceUnavailable: { title: "Microsoft 登入服務暫時無法使用", body: "Microsoft 服務發生故障，並非帳號或網路問題。請稍後重試。" },
  other: { title: "Microsoft 登入失敗", body: (message: string, code: string) => `${message}（${code}）` },
  finishSetupFirst: (body: string | null) => (body === null ? FINISH_SETUP_FIRST : `${body}${FINISH_SETUP_FIRST}`),
} satisfies Copy<typeof zh.MICROSOFT_FAILURE_COPY>;

export const AUTHLIB_COPY = {
  title: "新增外置登入帳號",
  serverLabel: "驗證伺服器位址",
  serverPlaceholder: (url: string) => `例如 ${url}`,
  preset: "LittleSkin",
  httpWarning: "此位址未使用 https，密碼將以明文傳輸",
  next: "下一步",
  unreachable: { title: "無法連線到此位址", body: "請檢查位址是否正確，或稍後重試。" },
  notYggdrasil: { title: "此位址不是外置登入伺服器", body: "需要支援 authlib-injector 的驗證伺服器位址。皮膚站的說明頁面通常會提供。" },
  serverDown: { title: "此伺服器暫時無法使用", body: "伺服器發生故障，位址填寫無誤。請稍後重試。" },
  loginServiceDown: { title: "登入服務暫時無法使用", body: "伺服器發生故障，並非帳號或密碼問題。請稍後重試。" },
  username: "電子郵件或使用者名稱",
  password: "密碼",
  passwordNote: `密碼僅用於此次登入，${APP_NAME_ZH_TW}不會儲存`,
  login: "登入",
  badCredentials: "帳號或密碼不正確",
  network: "網路連線失敗",
  retry: "重試",
  pickProfile: "使用此角色",
  noProfile: { title: "此帳號尚無角色", body: "請先在皮膚站建立一個角色，然後再登入。" },
} satisfies Copy<typeof zh.AUTHLIB_COPY>;

export const NO_ACCOUNT_COPY = {
  title: "尚無帳號",
  body: "啟動遊戲需要一個帳號。正版玩家請新增 Microsoft 帳號，單人遊戲或離線伺服器可使用離線帳號。",
  addOffline: "新增離線帳號",
  addMicrosoft: "新增 Microsoft 帳號",
  addAuthlib: "外置登入",
  needsNetwork: "連上網路後才能登入",
} satisfies Copy<typeof zh.NO_ACCOUNT_COPY>;
