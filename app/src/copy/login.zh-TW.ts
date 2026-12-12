// 登录弹窗文案的繁体中文译表。

import type { Copy } from "../lib/i18n";
import { ACCOUNT_KIND_COPY, MICROSOFT_LOGIN_COPY } from "./accounts.zh-TW";
import type * as zh from "./login.zh-CN";

export const DEVICE_DIALOG_COPY = {
  title: "新增 Microsoft 帳號",
  doneTitle: "登入完成",
  subtitle: "請在瀏覽器中登入 Microsoft 帳號，完成後此處將自動繼續",
  successSub: "正版驗證已通過，之後啟動遊戲將使用此帳號",
  accountLine: `${ACCOUNT_KIND_COPY.microsoft} · ${MICROSOFT_LOGIN_COPY.setCurrent}`,
  codeLabel: (code: string) => `登入代碼 ${code}`,
  remaining: "代碼剩餘有效時間",
  scamNote: "請只在自己點選登入後輸入此代碼。他人提供的登入代碼都是詐騙。",
  close: "關閉",
  copied: "已複製",
  cancelLogin: "取消登入",
} satisfies Copy<typeof zh.DEVICE_DIALOG_COPY>;

export const OFFLINE_DIALOG_COPY = {
  title: "新增離線帳號",
  subtitle: "不連網、不驗證正版，用於遊玩單人世界或離線伺服器",
  nameLabel: "使用者名稱",
  placeholder: "例如 Sakura_Miner",
  uuidLabel: "UUID",
  uuidEmpty: "輸入使用者名稱後產生",
  note: "同一使用者名稱在任何電腦上產生的 UUID 均相同，單人存檔中的物品與進度綁定於此 UUID。變更使用者名稱即視為另一名玩家。",
  preview: (name: string) => `${name} 的角色預覽`,
  previewEmpty: "角色預覽：Steve 與 Alex",
  cancel: "取消",
} satisfies Copy<typeof zh.OFFLINE_DIALOG_COPY>;

export const LOGIN_ERROR = {
  close: "無法關閉登入對話方塊",
  openPage: "無法開啟網頁",
  probe: "無法連線至外置登入伺服器",
} satisfies Copy<typeof zh.LOGIN_ERROR>;

export const AUTHLIB_DIALOG_COPY = {
  steps: ["伺服器", "登入", "選擇角色"],
  stepsLabel: "外置登入的步驟",
  cancel: "取消",
  back: "上一步",
  willUse: (url: string) => `將使用 ${url}`,
  invalidUrl: "網址無效",
  showPassword: "顯示密碼",
  profiles: "選擇一個角色",
  profileHint: (server: string) => `此帳號在 ${server} 上有多個角色，請選擇進入遊戲時使用的角色`,
  changeServer: "更換伺服器",
} satisfies Copy<typeof zh.AUTHLIB_DIALOG_COPY>;
