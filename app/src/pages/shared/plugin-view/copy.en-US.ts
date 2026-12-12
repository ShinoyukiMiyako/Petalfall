// 插件卡与实例「扩展」标签文案的英文译表。

import type { Copy } from "../../../lib/i18n";
import type * as zh from "./copy.zh-CN";

const DETAILS_IN_LOG = "Details are in the plugin log.";

export const PLUGIN_VIEW_COPY = {
  source: (name: string) => `Plugin “${name}”`,
  progressLabel: "Plugin progress",
  loadFailed: "Couldn't load the plugin interface",
  failure: {
    timeout: "The plugin took too long to respond",
    memory: "The plugin exceeded its memory limit",
    exception: "The plugin ran into an error",
    crashed: "The plugin stopped unexpectedly",
    cancelled: "The plugin call was canceled",
  },
  exceptionBody: DETAILS_IN_LOG,
  // 译过的后端原因与标题是同一句话
  callFailedBody: (_message: string) => DETAILS_IN_LOG,
  invalidView: "The plugin provided an invalid interface",
  // 原因只有简体中文的一句，同一句已写进插件日志
  invalidViewBody: (_reason: string) => DETAILS_IN_LOG,
  disabled: "Plugin disabled",
  retry: "Retry",
  openUrlFailed: "Couldn't open the link from the plugin",
} satisfies Copy<typeof zh.PLUGIN_VIEW_COPY>;
