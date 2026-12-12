// 复制实例弹窗文案的简体中文源表。拦截项的原因与动作失败的标题跨页共用，取自 copy/flows 的 cloneBlockerReason 与 ACTION_ERROR。

import { formatBytes } from "../../domain/format";

export const CLONE_COPY = {
  title: "复制实例",
  subtitle: (name: string) => `在当前游戏目录中创建「${name}」的副本`,
  nameLabel: "新实例名称",
  /** 新实例默认名的底子，重名时由 defaultInstanceName 追加序号。 */
  defaultName: (name: string) => `${name} 副本`,
  checking: "正在检查实例文件…",
  previewError: (reason: string) => `无法检查实例文件：${reason}`,
  retry: "重试",
  size: "复制内容",
  sizeValue: (bytes: number, files: number) => `${formatBytes(bytes)} · ${files} 个文件`,
  free: "可用空间",
  notIsolated: "此实例未启用版本隔离，副本将与原实例共用 Mod 与存档。",
  /** 不随复制的是落樱记的启动日志；游戏自己写的 logs 文件夹在实例目录里，照常复制。 */
  excluded: "游玩记录、存档备份与启动日志不会复制。",
  blockedTitle: "当前无法复制",
  /** 照搬不了的链接所在位置，相对实例文件夹。 */
  linkPaths: (paths: readonly string[]) => `涉及的路径：${paths.join("、")}`,
  cancel: "取消",
  confirm: "复制",
  /** 以下是主按钮禁用时悬停提示里的原因：一句原因，不带进行中的省略号。 */
  checkingReason: "正在检查实例文件",
  previewFailedReason: "实例文件检查失败。请重试后再复制",
} as const;
