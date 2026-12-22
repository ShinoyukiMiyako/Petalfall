// 账户页文案的简体中文源表。跨页面共用的（账户类型名、通知标题、动作失败标题）取自 copy/flows，这里不重复。
// 账户名不加直角引号；副标题例外，沿用账户页定稿的「启动游戏时使用「名称」」写法。

import type { AccountKind } from "../../domain/types";
import { APP_NAME } from "../../lib/app-info";

export const ACCOUNTS_COPY = {
  title: "账户",
  subtitle: (count: number, current: string) => `${count} 个账户 · 启动游戏时使用「${current}」`,
  subtitleNone: "暂无可用的账户",

  addOther: "添加其他账户",
  addMicrosoft: "添加微软账户",
  menuOffline: "离线账户",
  menuAuthlib: "外置登录",

  currentTag: "当前账户",
  addedAgo: (relative: string) => `添加于 ${relative}`,
  verifiedSuffix: "正版已验证",
  reloginSuffix: "需要重新登录",
  copyUuid: "复制 UUID",
  kvMethod: "验证方式",
  kvLastVerified: "上次验证",
  kvAdded: "添加日期",
  method: {
    microsoft: "微软账户登录",
    authlib: (server: string) => `${server} 的 Yggdrasil 验证`,
    offline: "不经过验证，只用于单人与离线服务器",
  },
  refresh: "刷新账户信息",
  relogin: "重新登录",
  refreshed: "账户信息已更新",
  deleteAccount: "删除账户",
  setCurrent: "设为当前账户",
  moreActions: (name: string) => `${name} 的更多操作`,

  allAccounts: "全部账户",
  count: (count: number) => `${count} 个`,
  inUse: "使用中",
  expiredTag: "需要重新登录",
  switchTo: "切换到此账户",

  addCard: "添加账户",
  addOptions: {
    microsoft: { name: "微软账户", description: "正版验证，可进入所有在线服务器" },
    offline: { name: "离线账户", description: "无需联网，适用于单人游戏与离线服务器" },
    authlib: { name: "外置登录", description: "LittleSkin 等第三方认证服务器" },
  },

  empty: {
    title: "暂无账户",
    body: "启动游戏需要一个账户。正版玩家请添加微软账户，单人游戏或离线服务器可使用离线账户。",
    addOffline: "添加离线账户",
    addAuthlib: "添加外置登录账户",
  },

  retry: "重试",

  offline: {
    title: "无网络连接",
    body: "添加微软账户、外置登录、刷新账户信息与更换皮肤需要联网。离线账户仍可正常使用。",
    needsNetwork: "联网后才能登录",
  },
} as const;

/** 「皮肤与披风」入口与弹窗。 */
export const SKIN_COPY = {
  entry: "皮肤与披风",
  title: "皮肤与披风",
  current: "当前皮肤",
  next: "新皮肤",
  pick: "选择图片",
  nextEmpty: "拖入皮肤图片，或选择图片",
  pickHint: "支持 64x64 或 64x32 的 PNG 图片",
  model: "体型",
  wide: "宽臂（Steve）",
  slim: "细臂（Alex）",
  slimNeedsModern: "64x32 的旧格式皮肤只支持宽臂",
  notAllowed: (server: string) => `${server} 不允许从${APP_NAME}上传皮肤，请在该服务器的网站上更换`,
  notAllowedReason: (server: string) => `${server} 不允许从${APP_NAME}上传皮肤`,
  checking: "正在确认服务器是否允许上传…",
  optionsFailed: "无法确认服务器是否允许上传皮肤",
  retry: "重试",
  noticeMicrosoft: "上传的图片将发送到 Mojang 的服务器，所有玩家都能看到。请只上传有权使用的图片，并遵守 Minecraft 社区准则。",
  noticeAuthlib: (server: string) =>
    `上传的图片将发送到 ${server}，所有玩家都能看到。请只上传有权使用的图片，并遵守 Minecraft 社区准则。部分皮肤站上传时将扣除积分，图片也将存入该站的衣柜。`,
  upload: "上传皮肤",
  close: "关闭",
  noDraft: "请先选择图片",
  busy: "正在更换皮肤…",
  needsNetwork: "联网后才能更换皮肤",
  cooldown: (seconds: number) => `请求过于频繁，请在 ${seconds} 秒后重试`,
  reset: "恢复默认皮肤",
  resetConfirm: { title: "恢复默认皮肤？", body: "此账户的皮肤将恢复为默认皮肤。所有玩家都将看到这一变化。", confirmLabel: "恢复默认" },
  changed: { title: "皮肤已更换", body: "游戏中需重新进入世界或服务器后才能显示新皮肤" },
  resetDone: { title: "已恢复默认皮肤", body: "游戏中需重新进入世界或服务器后才能显示" },
  revert: "换回上一张",
  revertToDefault: "恢复默认",
  revertFailed: "无法换回上一张皮肤",
  accountRemoved: (name: string) => `服务器上的更换已生效。账户 ${name} 已在更换期间删除`,
  stale: { title: "新皮肤可能稍后才显示", body: "服务器已接受此次更换，读回的档案仍是之前的皮肤。请稍后刷新账户信息" },
  pickDialogFailed: "无法打开选择图片的对话框",
  prepareFailed: "无法读取皮肤图片",
  uploadFailed: "无法更换皮肤",
  resetFailed: "无法恢复默认皮肤",
  copyError: "复制错误信息",
  fileError: {
    unreadable: "无法读取图片，请确认文件存在且未被占用",
    too_large: "图片超过 1 MB，不是有效的皮肤文件",
    unsupported_format: "只支持 PNG 图片",
    bad_size: (width: number, height: number) => `图片尺寸为 ${width}x${height}，皮肤只支持 64x64 或 64x32`,
    decode_failed: "无法解码图片，文件可能已损坏",
  },
} as const;

/** 「皮肤与披风」弹窗里的披风区。 */
export const CAPE_COPY = {
  title: "披风",
  instantHint: "选择后立即生效",
  hide: "不显示披风",
  unnamed: "未命名披风",
  current: "当前",
  empty: "此账户暂无披风",
  listFailed: "无法读取此账户的披风",
  retry: "重试",
  pick: "选择图片",
  pickHint: "请选择一张 64x32 的 PNG 图片",
  draftLabel: "新披风",
  upload: "上传披风",
  clear: "清除披风",
  clearConfirm: { title: "清除披风？", body: "清除后游戏中将不再显示披风。", confirmLabel: "清除披风" },
  notAllowed: (server: string) => `${server} 不允许从${APP_NAME}上传披风，请在该服务器的网站上更换`,
  notAllowedReason: (server: string) => `${server} 不允许从${APP_NAME}上传披风`,
  optionsFailed: "无法确认服务器是否允许上传披风",
  noDraft: "请先选择图片",
  busy: "正在更换披风…",
  needsNetwork: "联网后才能更换披风",
  changed: { title: "披风已更换", body: "游戏中需重新进入世界或服务器后才能显示新披风" },
  hidden: { title: "已不显示披风", body: "游戏中需重新进入世界或服务器后才能生效" },
  cleared: { title: "披风已清除", body: "游戏中需重新进入世界或服务器后才能生效" },
  stale: { title: "更改可能稍后才显示", body: "服务器已接受此次更改，读回的档案仍是之前的披风。请稍后刷新账户信息" },
  changeFailed: "无法更换披风",
  uploadFailed: "无法上传披风",
  clearFailed: "无法清除披风",
  prepareFailed: "无法读取披风图片",
  copyError: "复制错误信息",
  fileError: {
    unreadable: "无法读取图片，请确认文件存在且未被占用",
    too_large: "图片超过 1 MB，不是有效的披风文件",
    unsupported_format: "只支持 PNG 图片",
    bad_size: (width: number, height: number) => `图片尺寸为 ${width}x${height}，披风只支持 64x32`,
    decode_failed: "无法解码图片，文件可能已损坏",
  },
} as const;

/** 卡片舞台左上角的类型短标。 */
export const KIND_SHORT: Readonly<Record<AccountKind, string>> = {
  microsoft: "微软",
  authlib: "外置",
  offline: "离线",
};

/** 删除账户的二次确认。后果一句一条，每句自带句号，由 body 接成一段。 */
export const DELETE_COPY = {
  title: (name: string) => `删除账户 ${name}？`,
  base: "将只移除登录信息，不影响任何存档。",
  switchTo: (next: string) => `删除后将切换到 ${next}。`,
  // 删掉正在用的离线账户、又没有别的离线账户时，后端回到上一次选中的微软或外置登录账户；
  // 有多个这类账户时前端不知道是哪一个，只说回到哪一类
  switchToPreviousCredential: "删除后将切换回之前使用的微软或外置登录账户。",
  last: "这是最后一个账户，删除后需要重新添加才能启动游戏。",
  microsoft: "再次使用时需要重新登录。",
  running: "正在运行的游戏不受影响。",
  body: (sentences: readonly string[]) => sentences.join(""),
  confirm: "删除账户",
} as const;
