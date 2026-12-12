// 插件卡与实例「扩展」标签文案的简体中文源表。

import type { PluginCallFailure } from "./model";

export const PLUGIN_VIEW_COPY = {
  /** 卡片头的副标题：内容出自哪个插件。 */
  source: (name: string) => `插件「${name}」`,
  /** 进度节点没有给说明文字时读屏用的名称。 */
  progressLabel: "插件进度",
  loadFailed: "无法加载插件界面",
  failure: {
    timeout: "插件响应超时",
    memory: "插件占用的内存超过上限",
    exception: "插件运行出错",
    crashed: "插件意外终止",
    cancelled: "插件调用已取消",
  } satisfies Record<PluginCallFailure, string>,
  /** 插件脚本抛异常时给用户的固定说明：不原样展示插件脚本抛出的异常正文。 */
  exceptionBody: "详细信息已记录到插件日志。",
  /** 超时、内存超限、意外终止与取消：后端给的原因是一句简体中文，原样显示；其他语言的那一句与标题重复，改为指向插件日志。 */
  callFailedBody: (message: string) => message,
  invalidView: "插件给出的界面无效",
  /** 后端给的原因是一句简体中文，原样显示；其他语言改为指向插件日志。 */
  invalidViewBody: (reason: string) => reason,
  disabled: "插件已停用",
  retry: "重试",
  openUrlFailed: "无法打开插件提供的链接",
} as const;
