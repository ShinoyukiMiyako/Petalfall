// 登录弹窗文案的简体中文源表；与账户页、启动拦截共用的词（按钮名、失败对照、外置登录说明）从 accounts.zh-CN.ts 取。

import { ACCOUNT_KIND_COPY, MICROSOFT_LOGIN_COPY } from "./accounts.zh-CN";

export const DEVICE_DIALOG_COPY = {
  title: "添加微软账户",
  doneTitle: "登录完成",
  subtitle: "请在浏览器中登录微软账户，完成后此处将自动继续",
  successSub: "正版验证已通过，后续启动游戏将使用此账户",
  accountLine: `${ACCOUNT_KIND_COPY.microsoft} · ${MICROSOFT_LOGIN_COPY.setCurrent}`,
  codeLabel: (code: string) => `登录代码 ${code}`,
  remaining: "代码剩余有效期",
  /** 代码格下方常驻：借登录代码骗走账户的手法，是让人输入别人发来的代码。 */
  scamNote: "只在自己点击登录后输入此代码。他人提供的登录代码均为骗局。",
  close: "关闭",
  copied: "已复制",
  cancelLogin: "取消登录",
} as const;

export const OFFLINE_DIALOG_COPY = {
  title: "添加离线账户",
  subtitle: "不联网、不验证正版，用于游玩单人世界或离线服务器",
  nameLabel: "用户名",
  placeholder: "例如 Sakura_Miner",
  uuidLabel: "UUID",
  uuidEmpty: "输入用户名后生成",
  note: "同一用户名在任何电脑上生成的 UUID 均相同，单人存档中的物品与进度绑定在此 UUID 上。更改用户名即视为另一名玩家。",
  preview: (name: string) => `${name} 的角色预览`,
  previewEmpty: "角色预览：史蒂夫与艾利克斯",
  cancel: "取消",
} as const;

/** 经外层统一错误处理执行时的失败标题。 */
export const LOGIN_ERROR = {
  close: "无法关闭登录弹窗",
  openPage: "无法打开网页",
  probe: "无法连接外置登录服务器",
} as const;

export const AUTHLIB_DIALOG_COPY = {
  steps: ["服务器", "登录", "选择角色"],
  stepsLabel: "外置登录的步骤",
  cancel: "取消",
  back: "上一步",
  willUse: (url: string) => `将使用 ${url}`,
  invalidUrl: "网址无效",
  showPassword: "显示密码",
  profiles: "选择一个角色",
  profileHint: (server: string) => `此账户在 ${server} 上有多个角色，请选择进入游戏时使用的角色`,
  changeServer: "更换服务器",
} as const;
