// 读取其他启动器版本设置的入口与弹窗，文案的英文译表。

import { APP_NAME_EN } from "../../lib/app-info";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./launcher-settings-copy.zh-CN";

export const LAUNCHER_SETTINGS_COPY = {
  entry: "Read PCL and HMCL version settings",
  intro: `The version isolation, maximum memory, Java, JVM arguments and window settings saved for individual versions in PCL and HMCL will be written to the instances with the same names in the current game directory. Anything you've already changed in ${APP_NAME_EN} stays as it is.`,
  reading: "Reading version settings…",
  retry: "Retry",
  listLabel: "Version settings by instance",
  emptyTitle: "No PCL or HMCL version settings in the current game directory",
  emptyBody: "To read another game directory, switch to it first.",
  writes: (n: number) => (n === 1 ? "1 setting to write" : `${n} settings to write`),
  upToDate: "Nothing to write",
  kept: (fields: readonly string[]) => `Keeping the settings from ${APP_NAME_EN}: ${fields.join(", ")}`,
  ignoredTitle: "These settings won't be migrated",
  ignoredItem: (key: string, reason: string) => `${key}: ${reason}`,
  unreadable: "Unreadable",
  on: "On",
  off: "Off",
  resolution: (width: number, height: number) => `${width} × ${height}`,
  cancel: "Cancel",
  submit: "Write settings",
  nothingToWrite: "No settings to write",
  applied: (n: number) => `Settings written to ${n === 1 ? "1 instance" : `${n} instances`}`,
} satisfies Copy<typeof zh.LAUNCHER_SETTINGS_COPY>;
