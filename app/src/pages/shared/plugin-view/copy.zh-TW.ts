// 插件卡与实例「扩展」标签文案的繁体中文译表。

import type { Copy } from "../../../lib/i18n";
import type * as zh from "./copy.zh-CN";

const DETAILS_IN_LOG = "詳細資訊已寫入外掛記錄檔。";

export const PLUGIN_VIEW_COPY = {
  source: (name: string) => `外掛「${name}」`,
  progressLabel: "外掛進度",
  loadFailed: "無法載入外掛介面",
  failure: {
    timeout: "外掛回應逾時",
    memory: "外掛佔用的記憶體超過上限",
    exception: "外掛執行時發生錯誤",
    crashed: "外掛意外終止",
    cancelled: "外掛呼叫已取消",
  },
  exceptionBody: DETAILS_IN_LOG,
  // 译过的后端原因与标题是同一句话
  callFailedBody: (_message: string) => DETAILS_IN_LOG,
  invalidView: "外掛提供的介面無效",
  // 原因只有简体中文的一句，同一句已写进插件日志
  invalidViewBody: (_reason: string) => DETAILS_IN_LOG,
  disabled: "外掛已停用",
  retry: "重試",
  openUrlFailed: "無法開啟外掛提供的連結",
} satisfies Copy<typeof zh.PLUGIN_VIEW_COPY>;
