// 账户页文案的英文译表。「离线服务器」按 Minecraft 英文里的叫法写 offline-mode server；社区准则用 Mojang 的正式名称。

import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const ACCOUNTS_COPY = {
  title: "Accounts",
  subtitle: (count, current) => `${count} ${count === 1 ? "account" : "accounts"} · The game launches as “${current}”`,
  subtitleNone: "No accounts available",

  addOther: "Add other account",
  addMicrosoft: "Add Microsoft account",
  menuOffline: "Offline account",
  menuAuthlib: "authlib-injector",

  currentTag: "Current account",
  addedAgo: (relative) => `Added ${relative}`,
  verifiedSuffix: "Game ownership verified",
  reloginSuffix: "Sign-in required",
  copyUuid: "Copy UUID",
  kvMethod: "Verification",
  kvLastVerified: "Last verified",
  kvAdded: "Date added",
  method: {
    microsoft: "Microsoft sign-in",
    authlib: (server) => `Yggdrasil via ${server}`,
    offline: "None, for singleplayer and offline-mode servers only",
  },
  refresh: "Refresh account info",
  // 卡片底部一行要放下「Expired」标签与这个按钮，按钮用短的说法
  relogin: "Sign in",
  refreshed: "Account info updated",
  deleteAccount: "Delete account",
  setCurrent: "Set as current account",
  moreActions: (name) => `More actions for ${name}`,

  allAccounts: "All accounts",
  count: (count) => `${count} total`,
  inUse: "In use",
  expiredTag: "Expired",
  switchTo: "Use this account",

  addCard: "Add account",
  addOptions: {
    microsoft: { name: "Microsoft", description: "Verified ownership, works on all servers" },
    offline: { name: "Offline", description: "For singleplayer and offline-mode servers" },
    authlib: { name: "authlib-injector", description: "Skin sites such as LittleSkin" },
  },

  empty: {
    title: "No accounts yet",
    body: "You need an account to play. If you own Minecraft, add a Microsoft account. For singleplayer or offline-mode servers, an offline account is enough.",
    addOffline: "Add offline account",
    addAuthlib: "Add authlib-injector account",
  },

  retry: "Retry",

  offline: {
    title: "No network connection",
    body: "Adding Microsoft or authlib-injector accounts, refreshing account info, and changing skins need an internet connection. Offline accounts still work as usual.",
    needsNetwork: "Connect to the internet to sign in",
  },
} satisfies Copy<typeof zh.ACCOUNTS_COPY>;

export const SKIN_COPY = {
  entry: "Skin & Cape",
  title: "Skin & Cape",
  current: "Current skin",
  next: "New skin",
  pick: "Choose image",
  nextEmpty: "Drag in a skin image, or choose one",
  pickHint: "Supports 64 × 64 or 64 × 32 PNG images",
  model: "Player model",
  wide: "Wide (Steve)",
  slim: "Slim (Alex)",
  slimNeedsModern: "Skins in the old 64 × 32 format only support the “Wide” model",
  notAllowed: (server) => `${server} doesn't allow uploading skins from ${APP_NAME_EN}. Please change your skin on that server's website`,
  notAllowedReason: (server) => `${server} doesn't allow uploading skins from ${APP_NAME_EN}`,
  checking: "Checking whether the server allows uploads…",
  optionsFailed: "Couldn't check whether the server allows uploading skins",
  retry: "Retry",
  noticeMicrosoft: "The image will be sent to Mojang's servers, where every player can see it. Only upload images you have the right to use, and follow the Minecraft Community Standards.",
  noticeAuthlib: (server) =>
    `The image will be sent to ${server}, where every player can see it. Only upload images you have the right to use, and follow the Minecraft Community Standards. Some skin sites charge points for an upload, and the image is also saved to your closet on that site.`,
  upload: "Upload skin",
  close: "Close",
  noDraft: "Choose an image first",
  busy: "Changing the skin…",
  needsNetwork: "Connect to the internet to change the skin",
  cooldown: (seconds) => `Too many requests. Try again in ${seconds} ${seconds === 1 ? "second" : "seconds"}`,
  reset: "Reset to default skin",
  resetConfirm: { title: "Reset to the default skin?", body: "This account's skin will be reset to the default one. Every player will see the change.", confirmLabel: "Reset to default" },
  changed: { title: "Skin changed", body: "To see the new skin in the game, rejoin the world or server" },
  resetDone: { title: "Skin reset to default", body: "To see it in the game, rejoin the world or server" },
  revert: "Use previous skin",
  revertToDefault: "Reset to default",
  revertFailed: "Couldn't go back to the previous skin",
  accountRemoved: (name) => `The change took effect on the server. Account ${name} was deleted in the meantime`,
  stale: { title: "The new skin may take a while to show", body: "The server accepted the change but still returns the old skin. Refresh account info later" },
  pickDialogFailed: "Couldn't open the image picker",
  prepareFailed: "Couldn't read the skin image",
  uploadFailed: "Couldn't change the skin",
  resetFailed: "Couldn't reset to the default skin",
  copyError: "Copy error details",
  fileError: {
    unreadable: "Couldn't read the image. Make sure the file exists and isn't in use by another program",
    too_large: "The image is larger than 1 MB, so it isn't a valid skin file",
    unsupported_format: "Only PNG images are supported",
    bad_size: (width, height) => `The image is ${width} × ${height}. Skins must be 64 × 64 or 64 × 32`,
    decode_failed: "Couldn't decode the image. The file may be damaged",
  },
} satisfies Copy<typeof zh.SKIN_COPY>;

export const CAPE_COPY = {
  title: "Cape",
  instantHint: "Your choice applies immediately",
  hide: "No cape",
  unnamed: "Unnamed cape",
  current: "In use",
  empty: "This account doesn't have any capes",
  listFailed: "Couldn't read this account's capes",
  retry: "Retry",
  pick: "Choose image",
  pickHint: "Choose a 64 × 32 PNG image",
  draftLabel: "New cape",
  upload: "Upload cape",
  clear: "Remove cape",
  clearConfirm: { title: "Remove the cape?", body: "The cape will no longer be shown in the game.", confirmLabel: "Remove cape" },
  notAllowed: (server) => `${server} doesn't allow uploading capes from ${APP_NAME_EN}. Please change your cape on that server's website`,
  notAllowedReason: (server) => `${server} doesn't allow uploading capes from ${APP_NAME_EN}`,
  optionsFailed: "Couldn't check whether the server allows uploading capes",
  noDraft: "Choose an image first",
  busy: "Changing the cape…",
  needsNetwork: "Connect to the internet to change the cape",
  changed: { title: "Cape changed", body: "To see the new cape in the game, rejoin the world or server" },
  hidden: { title: "Cape no longer shown", body: "Rejoin the world or server for this to take effect in the game" },
  cleared: { title: "Cape removed", body: "Rejoin the world or server for this to take effect in the game" },
  stale: { title: "The change may take a while to show", body: "The server accepted the change but still returns the old cape. Refresh account info later" },
  changeFailed: "Couldn't change the cape",
  uploadFailed: "Couldn't upload the cape",
  clearFailed: "Couldn't remove the cape",
  prepareFailed: "Couldn't read the cape image",
  copyError: "Copy error details",
  fileError: {
    unreadable: "Couldn't read the image. Make sure the file exists and isn't in use by another program",
    too_large: "The image is larger than 1 MB, so it isn't a valid cape file",
    unsupported_format: "Only PNG images are supported",
    bad_size: (width, height) => `The image is ${width} × ${height}. Capes must be 64 × 32`,
    decode_failed: "Couldn't decode the image. The file may be damaged",
  },
} satisfies Copy<typeof zh.CAPE_COPY>;

export const KIND_SHORT = {
  microsoft: "Microsoft",
  authlib: "authlib",
  offline: "Offline",
} satisfies Copy<typeof zh.KIND_SHORT>;

export const DELETE_COPY = {
  title: (name) => `Delete account ${name}?`,
  base: "Only the sign-in info will be removed. Your worlds won't be affected.",
  switchTo: (next) => `The current account will switch to ${next}.`,
  switchToPreviousCredential: "The current account will switch back to the Microsoft or authlib-injector account you used before.",
  last: "This is the last account, so you'll need to add one again before you can launch the game.",
  microsoft: "To use this account later, you'll need to sign in again.",
  running: "Running games won't be affected.",
  body: (sentences) => sentences.join(" "),
  confirm: "Delete account",
} satisfies Copy<typeof zh.DELETE_COPY>;
