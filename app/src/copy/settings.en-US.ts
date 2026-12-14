// 全局设置项选项文案的英文译表。

import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./settings.zh-CN";

export const MODE_TEXT = {
  day: { label: "Day", desc: "Pale pink and white, suited to daytime" },
  night: { label: "Night", desc: "Deep purple-gray with amethyst accents" },
  system: { label: "Match system", desc: "Follows the light or dark mode in Windows" },
} satisfies Copy<typeof zh.MODE_TEXT>;

export const ACCENT_LABEL = {
  sakura: "Cherry pink",
  amethyst: "Amethyst",
  moss: "Moss",
} satisfies Copy<typeof zh.ACCENT_LABEL>;

export const JAVA_SOURCE_LABEL = {
  managed: "Managed",
  manual: "Added manually",
  registry: "Registry",
  java_home: "JAVA_HOME",
  common_dir: "Common folder",
  path: "PATH",
} satisfies Copy<typeof zh.JAVA_SOURCE_LABEL>;

export const INTERFACE_COPY = {
  title: "Interface",
  language: "Language",
  reloadNote: "Changes take effect after you reload.",
  reload: "Reload",
  reloadBlocked: {
    tasks: "Can't reload while downloads are in progress",
    game: "Can't reload while the game is running",
    update: `Can't reload while ${APP_NAME_EN} is updating`,
  },
} satisfies Copy<typeof zh.INTERFACE_COPY>;
