// 插件系统多处共用文案的简体中文源表。只放文字：字符串，或只做插值的函数。

import type { PluginDisabledReason } from "../ipc/plugins";
import { APP_NAME } from "../lib/app-info";

const SCREENED_RUN_COMMAND = "此处文字提到运行命令。请勿按第三方的提示运行命令或向「运行」对话框粘贴内容。";

export const PLUGIN_COPY = {
  thirdParty: "第三方",
  notifyTitle: (name: string) => `插件「${name}」`,
  urlConfirmTitle: (name: string) => `打开插件「${name}」提供的链接？`,
  urlConfirmBody: "将在浏览器中打开以下网址：",
  urlConfirmAction: "打开",
  screenedDeviceCode: "此处文字疑似引导输入微软登录代码，已隐藏。请勿输入他人提供的代码。",
  /** 同一句用作通知正文：句末不加句号。 */
  screenedDeviceCodeNotice: "此处文字疑似引导输入微软登录代码，已隐藏。请勿输入他人提供的代码",
  screenedRunCommand: SCREENED_RUN_COMMAND,
  /** 通知正文：警告在前，原文照常跟在后面。 */
  screenedRunCommandNotice: (text: string) => `${SCREENED_RUN_COMMAND}${text}`,
  installWarning: `插件不能经${APP_NAME}读取已登录的账户。请勿在任何插件中输入密码，也不要按插件的提示到别处输入代码或运行命令。`,
  commandFailed: (name: string) => `插件「${name}」的命令执行失败`,
  /** 已装插件的清单读不出时，写在简介的位置。 */
  manifestUnreadable: (reason: string) => `无法读取插件清单：${reason}`,
  disabled: {
    crashed: (name: string) => `插件「${name}」多次出错，已停用`,
    revoked_malicious: (name: string) => `插件「${name}」已被标记为恶意插件，已停用`,
    revoked_defect: (name: string) => `插件「${name}」存在缺陷，已停用`,
    runtime_off: () => "插件运行时已被远程停用",
  } satisfies Record<PluginDisabledReason, (name: string) => string>,
} as const;
