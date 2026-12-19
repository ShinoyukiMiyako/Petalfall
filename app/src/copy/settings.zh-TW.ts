// 全局设置项选项文案的繁体中文译表。

import { APP_NAME_ZH_TW } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./settings.zh-CN";

export const MODE_TEXT = {
  day: { label: "日櫻", desc: "淺粉白底，適合白天" },
  night: { label: "夜櫻", desc: "深紫灰底與紫水晶點綴" },
  system: { label: "跟隨系統", desc: "隨 Windows 的淺色、深色模式切換" },
} satisfies Copy<typeof zh.MODE_TEXT>;

export const ACCENT_LABEL = {
  sakura: "櫻粉",
  amethyst: "紫水晶",
  moss: "青苔",
} satisfies Copy<typeof zh.ACCENT_LABEL>;

export const JAVA_SOURCE_LABEL = {
  managed: "託管",
  manual: "手動新增",
  registry: "登錄檔",
  java_home: "JAVA_HOME",
  common_dir: "常用目錄",
  path: "PATH",
} satisfies Copy<typeof zh.JAVA_SOURCE_LABEL>;

export const INTERFACE_COPY = {
  title: "介面",
  language: "語言",
  reloadNote: "變更將在重新載入介面後生效",
  reload: "重新載入",
  reloadBlocked: {
    tasks: "下載任務進行中，暫時無法重新載入",
    game: "遊戲執行中，暫時無法重新載入",
    update: `${APP_NAME_ZH_TW}更新進行中，暫時無法重新載入`,
  },
} satisfies Copy<typeof zh.INTERFACE_COPY>;
