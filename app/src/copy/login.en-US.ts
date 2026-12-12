// 登录弹窗文案的英文译表。

import type { Copy } from "../lib/i18n";
import { ACCOUNT_KIND_COPY, MICROSOFT_LOGIN_COPY } from "./accounts.en-US";
import type * as zh from "./login.zh-CN";

export const DEVICE_DIALOG_COPY = {
  title: "Add Microsoft account",
  doneTitle: "Signed in",
  subtitle: "Sign in to your Microsoft account in the browser, and this window will continue automatically",
  successSub: "Game ownership is verified, and this account will be used to launch the game from now on",
  accountLine: `${ACCOUNT_KIND_COPY.microsoft} · ${MICROSOFT_LOGIN_COPY.setCurrent}`,
  codeLabel: (code: string) => `Sign-in code ${code}`,
  remaining: "Time left before the code expires",
  scamNote: "Only enter this code if you started the sign-in yourself. A sign-in code given to you by someone else is always a scam.",
  close: "Close",
  copied: "Copied",
  cancelLogin: "Cancel sign-in",
} satisfies Copy<typeof zh.DEVICE_DIALOG_COPY>;

export const OFFLINE_DIALOG_COPY = {
  title: "Add offline account",
  subtitle: "Works without internet or an ownership check, for singleplayer worlds and offline-mode servers",
  nameLabel: "Username",
  placeholder: "e.g. Sakura_Miner",
  uuidLabel: "UUID",
  uuidEmpty: "Generated once you enter a username",
  note: "The same username gives the same UUID on any computer, and items and progress in singleplayer worlds are tied to it. Changing the username makes you a different player.",
  preview: (name: string) => `Character preview for ${name}`,
  previewEmpty: "Character preview: Steve and Alex",
  cancel: "Cancel",
} satisfies Copy<typeof zh.OFFLINE_DIALOG_COPY>;

export const LOGIN_ERROR = {
  close: "Couldn't close the sign-in window",
  openPage: "Couldn't open the web page",
  probe: "Couldn't connect to the authlib-injector server",
} satisfies Copy<typeof zh.LOGIN_ERROR>;

export const AUTHLIB_DIALOG_COPY = {
  steps: ["Server", "Sign in", "Choose profile"],
  stepsLabel: "authlib-injector sign-in steps",
  cancel: "Cancel",
  back: "Back",
  willUse: (url: string) => `Will use ${url}`,
  invalidUrl: "Invalid address",
  showPassword: "Show password",
  profiles: "Choose a profile",
  profileHint: (server: string) => `This account has several profiles on ${server}. Choose the one to play as`,
  changeServer: "Change server",
} satisfies Copy<typeof zh.AUTHLIB_DIALOG_COPY>;
