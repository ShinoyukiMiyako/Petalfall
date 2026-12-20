// 插件系统多处共用文案的英文译表。

import type { Copy } from "../lib/i18n";
import { APP_NAME_EN } from "../lib/app-info";
import type * as zh from "./plugins.zh-CN";

// 这两句也用在右下角通知里，正文只有三行、每行约 35 个字符
const SCREENED_RUN_COMMAND = "This text mentions running a command. Don't run or paste commands from third parties.";

export const PLUGIN_COPY = {
  thirdParty: "Third-party",
  notifyTitle: (name: string) => `Plugin “${name}”`,
  urlConfirmTitle: (name: string) => `Open the link from plugin “${name}”?`,
  urlConfirmBody: "This address will open in your browser:",
  urlConfirmAction: "Open",
  screenedDeviceCode: "Text hidden. It may ask for a Microsoft sign-in code. Don't enter codes from anyone else.",
  screenedDeviceCodeNotice: "Text hidden. It may ask for a Microsoft sign-in code. Don't enter codes from anyone else",
  screenedRunCommand: SCREENED_RUN_COMMAND,
  screenedRunCommandNotice: (text: string) => `${SCREENED_RUN_COMMAND} ${text}`,
  installWarning: `Plugins can't read your signed-in accounts through ${APP_NAME_EN}. Don't enter passwords in any plugin, and don't follow a plugin's prompts to enter codes or run commands elsewhere.`,
  commandFailed: (name: string) => `Command from plugin “${name}” failed`,
  // 后端给的原因是中文，不写出来
  manifestUnreadable: (_reason: string) => "The plugin manifest couldn't be read. The files of the plugin may be missing or damaged.",
  disabled: {
    crashed: (name: string) => `Plugin “${name}” was disabled after repeated errors`,
    revoked_malicious: (name: string) => `Plugin “${name}” was marked as malicious and disabled`,
    revoked_defect: (name: string) => `Plugin “${name}” was disabled because of a defect`,
    runtime_off: () => "The plugin runtime has been disabled remotely",
  },
} satisfies Copy<typeof zh.PLUGIN_COPY>;
