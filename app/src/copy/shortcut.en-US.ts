// 桌面快捷方式文案的英文译表。

import type { Copy } from "../lib/i18n";
import type * as zh from "./shortcut.zh-CN";

export const SHORTCUT_COPY = {
  create: "Create desktop shortcut",
  pickerAction: "Create shortcut",
  pickerTitle: "Choose an instance for the shortcut",
  pickerLabel: (server: string) => `Choose an instance for the “${server}” shortcut`,
  pickerEmptyTitle: "No instance can be used for the shortcut yet",
  pickerEmptyBody: "Create an instance with version 1.6 or later, then create the shortcut.",
  worldName: (instance: string, world: string) => `${instance} - ${world}`,
  serverName: (instance: string, server: string) => `${instance} - ${server}`,
  created: (name: string) => `Desktop shortcut created for “${name}”`,
  createError: "Couldn't create the desktop shortcut",
  placeholder: "Can't create a shortcut until this new instance finishes installing",
  launchError: "Couldn't launch from the shortcut",
  invalid: "The shortcut's arguments aren't valid. Create the shortcut again",
  instanceGone: (name: string) => `The instance “${name}” wasn't found. It may have been deleted or renamed. Create the shortcut again`,
  otherDirectoryBusy: "This instance is in another game directory. A game is running, or a task is using the current game directory. You can switch once that finishes",
  readError: "Couldn't read the launch request from the shortcut",
} satisfies Copy<typeof zh.SHORTCUT_COPY>;
