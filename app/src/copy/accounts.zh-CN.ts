// 账户与登录文案的简体中文源表。只放文字：字符串，或只做插值的函数。

import { formatElapsed } from "../domain/format";
import { APP_NAME } from "../lib/app-info";

/** 账户类型；外置登录后面跟服务器名。 */
export const ACCOUNT_KIND_COPY = {
  microsoft: "微软账户",
  offline: "离线账户",
  authlib: (server: string) => `外置登录 · ${server}`,
} as const;

export const SKIN_DIALOG_SHORTCUT = "皮肤与披风…";

// ---------------------------------------------------------------- 登录

export const MICROSOFT_LOGIN_COPY = {
  fetching: "正在向微软获取登录代码…",
  stepOpen: "打开验证页面",
  copyLink: "复制链接",
  /** 链接旁的打开键：带代码打开的网页在代码失效时只有错误页，从这里打开原网址手动输入。 */
  openPlain: "打开网页，手动输入代码",
  stepCode: "输入下方的代码",
  copyAndOpen: "复制并打开网页",
  waiting: "正在等待在浏览器中完成登录…",
  expiresIn: (remainingMs: number) => `${formatElapsed(remainingMs)} 后过期`,
  expired: "代码已过期",
  reacquire: "重新获取代码",
  success: (name: string) => `已登录 ${name}`,
  updated: (name: string) => `已更新 ${name} 的登录`,
  setCurrent: "已设为当前账户",
  done: "完成",
  cancel: "取消",
} as const;

const FINISH_SETUP_FIRST = "请先完成向导，再到设置中填写或更换。";

/** 微软登录失败卡：每种失败的标题与正文，以及按钮。哪个错误码用哪一条、配哪几个按钮见 microsoftLoginFailure。 */
export const MICROSOFT_FAILURE_COPY = {
  action: {
    retry: "重试",
    reacquire: "重新获取代码",
    signInAgain: "重新登录",
    openXbox: "打开 xbox.com",
    openFamily: "打开 Microsoft 家庭",
    openXboxSite: "打开 Xbox 官网",
    openMinecraftSite: "打开 Minecraft 官网",
    useOffline: "改用离线账户",
    copyError: "复制错误信息",
  },
  unreachable: { title: "无法连接微软登录服务" },
  codeExpired: { title: "代码已过期", body: "请重新获取代码后重试。" },
  declined: { title: "授权被拒绝", body: "已在浏览器中拒绝此次登录。" },
  network: { title: "网络连接失败", body: "请检查网络后重试。" },
  noXboxAccount: { title: "尚未创建 Xbox 档案", body: "此微软账户尚未创建 Xbox 档案。请先在浏览器中登录一次 xbox.com，然后重试。" },
  childAccount: { title: "未成年账户需要家长许可", body: "请家庭组管理员在 Microsoft 家庭中将此账户加入家庭组，然后重试。" },
  regionUnavailable: { title: "所在地区不支持 Xbox Live", body: "此账户所在的国家或地区无法使用 Xbox Live 服务。" },
  adultVerification: {
    title: "需要完成成人身份验证",
    /** 后端没给出 XErr 时为 null。 */
    body: (xerr: number | null) => (xerr === null ? "请先在 Xbox 官网完成身份验证，然后重试。" : `请先在 Xbox 官网完成身份验证，然后重试（XErr ${xerr}）。`),
  },
  banned: { title: "此 Xbox 账户已被封禁", body: "无法使用该账户登录 Minecraft（XErr 2148916227）。" },
  noMinecraft: { title: "此账户没有 Minecraft", body: "未找到 Minecraft Java 版的购买记录或游戏档案。如已购买，请先在 Minecraft 官网设置档案名称，然后重试。" },
  serviceUnavailable: { title: "微软登录服务暂时不可用", body: "微软服务出现故障，并非账户或网络问题。请稍后重试。" },
  /** 没有专门说法的失败：原文加错误码。 */
  other: { title: "微软登录失败", body: (message: string, code: string) => `${message}（${code}）` },
  /** 首次启动向导里按钮去不了设置页时补在正文末尾的一句；原来没有正文时只有这一句。 */
  finishSetupFirst: (body: string | null) => (body === null ? FINISH_SETUP_FIRST : `${body}${FINISH_SETUP_FIRST}`),
} as const;

export const AUTHLIB_COPY = {
  title: "添加外置登录账户",
  serverLabel: "认证服务器地址",
  serverPlaceholder: (url: string) => `例如 ${url}`,
  preset: "LittleSkin",
  httpWarning: "此地址未使用 https，密码将以明文传输",
  next: "下一步",
  unreachable: { title: "无法连接此地址", body: "请检查地址是否正确，或稍后重试。" },
  notYggdrasil: { title: "此地址不是外置登录服务器", body: "需要支持 authlib-injector 的认证服务器地址。皮肤站的说明页中通常会提供该地址。" },
  serverDown: { title: "此服务器暂时不可用", body: "服务器出现故障，地址填写无误。请稍后重试。" },
  loginServiceDown: { title: "登录服务暂时不可用", body: "服务器出现故障，并非账户或密码问题。请稍后重试。" },
  username: "邮箱或用户名",
  password: "密码",
  passwordNote: `密码只用于此次登录，${APP_NAME}不会保存`,
  login: "登录",
  badCredentials: "账户或密码不正确",
  network: "网络连接失败",
  retry: "重试",
  pickProfile: "使用此角色",
  noProfile: { title: "此账户下暂无角色", body: "请先在皮肤站中创建一个角色，然后再登录。" },
} as const;

export const NO_ACCOUNT_COPY = {
  title: "暂无账户",
  body: "启动游戏需要一个账户。正版玩家请添加微软账户，单人游戏或离线服务器可使用离线账户。",
  addOffline: "添加离线账户",
  addMicrosoft: "添加微软账户",
  addAuthlib: "外置登录",
  /** 断网时微软与外置登录按钮的禁用原因，与账户页添加卡的说法一致。 */
  needsNetwork: "联网后才能登录",
} as const;
