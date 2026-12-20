// 账户与登录文案的英文译表。

import { formatElapsed } from "../domain/format";
import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./accounts.zh-CN";

export const ACCOUNT_KIND_COPY = {
  microsoft: "Microsoft account",
  offline: "Offline account",
  authlib: (server: string) => `authlib-injector · ${server}`,
} satisfies Copy<typeof zh.ACCOUNT_KIND_COPY>;

export const SKIN_DIALOG_SHORTCUT = "Skin & Cape…";

// ---------------------------------------------------------------- 登录

export const MICROSOFT_LOGIN_COPY = {
  fetching: "Getting a sign-in code from Microsoft…",
  stepOpen: "Open the verification page",
  copyLink: "Copy link",
  openPlain: "Open the page and enter the code manually",
  stepCode: "Enter the code below",
  copyAndOpen: "Copy and open page",
  waiting: "Waiting for sign-in to finish in the browser…",
  expiresIn: (remainingMs: number) => `Expires in ${formatElapsed(remainingMs)}`,
  expired: "Code expired",
  reacquire: "Get a new code",
  success: (name: string) => `Signed in as ${name}`,
  updated: (name: string) => `Signed in again as ${name}`,
  setCurrent: "Set as current account",
  done: "Done",
  cancel: "Cancel",
} satisfies Copy<typeof zh.MICROSOFT_LOGIN_COPY>;

const FINISH_SETUP_FIRST = "Finish the setup wizard first, then enter or change the client_id in Settings.";

export const MICROSOFT_FAILURE_COPY = {
  action: {
    retry: "Retry",
    reacquire: "Get a new code",
    signInAgain: "Sign in again",
    openXbox: "Open xbox.com",
    openFamily: "Open Microsoft Family Safety",
    openXboxSite: "Open Xbox website",
    openMinecraftSite: "Open Minecraft website",
    useOffline: "Use an offline account",
    copyError: "Copy error details",
  },
  unreachable: { title: "Couldn't reach the Microsoft sign-in service" },
  codeExpired: { title: "Code expired", body: "Get a new code and try again." },
  declined: { title: "Authorization declined", body: "This sign-in was declined in the browser." },
  network: { title: "Network connection failed", body: "Check your network and try again." },
  noXboxAccount: { title: "No Xbox profile yet", body: "This Microsoft account doesn't have an Xbox profile yet. Sign in to xbox.com once in your browser, then try again." },
  childAccount: { title: "Child account needs a parent's permission", body: "Ask your family group organizer to add this account to the family group in Microsoft Family Safety, then try again." },
  regionUnavailable: { title: "Xbox Live isn't supported in this region", body: "Xbox Live isn't available in this account's country or region." },
  adultVerification: {
    title: "Adult verification required",
    body: (xerr: number | null) => (xerr === null ? "Complete the verification on the Xbox website, then try again." : `Complete the verification on the Xbox website, then try again (XErr ${xerr}).`),
  },
  banned: { title: "This Xbox account is banned", body: "It can't be used to sign in to Minecraft (XErr 2148916227)." },
  noMinecraft: {
    title: "This account doesn't have Minecraft",
    body: "No purchase or game profile was found for Minecraft: Java Edition. If you already own it, choose a profile name on the Minecraft website, then try again.",
  },
  serviceUnavailable: { title: "Microsoft sign-in is temporarily unavailable", body: "This is an outage on Microsoft's side, not a problem with your account or network. Try again later." },
  other: { title: "Microsoft sign-in failed", body: (message: string, code: string) => `${message} (${code})` },
  finishSetupFirst: (body: string | null) => (body === null ? FINISH_SETUP_FIRST : `${body} ${FINISH_SETUP_FIRST}`),
} satisfies Copy<typeof zh.MICROSOFT_FAILURE_COPY>;

export const AUTHLIB_COPY = {
  title: "Add authlib-injector account",
  serverLabel: "Authentication server address",
  serverPlaceholder: (url: string) => `e.g. ${url}`,
  preset: "LittleSkin",
  httpWarning: "This address doesn't use HTTPS, so your password will be sent in plain text",
  next: "Next",
  unreachable: { title: "Couldn't connect to this address", body: "Check that the address is correct, or try again later." },
  notYggdrasil: {
    title: "This address isn't an authlib-injector server",
    body: "Enter the address of an authentication server that supports authlib-injector. Skin sites usually list it on their help page.",
  },
  serverDown: { title: "This server is temporarily unavailable", body: "The address is correct, but the server is having problems. Try again later." },
  loginServiceDown: { title: "Sign-in is temporarily unavailable", body: "This is a server problem, not an issue with your account or password. Try again later." },
  username: "Email or username",
  password: "Password",
  passwordNote: `Used only for this sign-in and never saved by ${APP_NAME_EN}`,
  login: "Sign in",
  badCredentials: "Incorrect username or password",
  network: "Network connection failed",
  retry: "Retry",
  pickProfile: "Use this profile",
  noProfile: { title: "This account has no profiles yet", body: "Create a profile on the skin site first, then sign in." },
} satisfies Copy<typeof zh.AUTHLIB_COPY>;

export const NO_ACCOUNT_COPY = {
  title: "No accounts yet",
  body: "You need an account to play. If you own Minecraft, add a Microsoft account. For singleplayer or offline-mode servers, an offline account is enough.",
  addOffline: "Add offline account",
  addMicrosoft: "Add Microsoft account",
  addAuthlib: "authlib-injector",
  needsNetwork: "Connect to the internet to sign in",
} satisfies Copy<typeof zh.NO_ACCOUNT_COPY>;
