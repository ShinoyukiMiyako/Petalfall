// 「从其他启动器导入」弹窗的文案。来源启动器的产品名取 copy/flows 的 FOREIGN_LAUNCHER_LABEL，原样显示；
// 失败通知的标题取 FOREIGN_ACTION_ERROR，与写入版本设置的弹窗同一套。

import { FOREIGN_LAUNCHER_LABEL } from "../../copy/flows";
import { formatBytes, formatCount, formatMemory } from "../../domain/format";
import type { SettingField } from "../../state/queries/foreign";

const { prism, multimc, modrinth_app: modrinthApp, curseforge } = FOREIGN_LAUNCHER_LABEL;

export const IMPORT_LAUNCHER_COPY = {
  title: "从其他启动器导入",

  pickFolder: "选择文件夹…",
  /** 打开系统选择文件夹对话框失败时的通知标题。 */
  pickFailed: "无法打开文件夹选择",
  readingFolder: (path: string) => `正在读取 ${path}…`,
  /** 用户选的文件夹认出了来源，里面却一个实例也没有。 */
  folderEmpty: "此文件夹中暂无实例",
  scanningLabel: "正在查找其他启动器的实例",
  retry: "重试",
  emptyTitle: "暂无可导入的实例",
  emptyBody: `未在默认位置找到 ${prism}、${multimc}、${modrinthApp} 或 ${curseforge} 的实例。请选择其他启动器或实例所在的文件夹。`,
  instancesLabel: (launcher: string) => `${launcher} 中的实例`,
  instanceMeta: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
  partialTag: "部分组件不导入",
  broken: (reason: string) => `无法读取：${reason}`,

  name: "名称",
  files: (files: number, bytes: number) => `将复制 ${formatCount(files)} 个文件，共 ${formatBytes(bytes)}`,
  links: (n: number) => `${n} 个链接不会复制`,
  showLinks: "查看",
  hideLinks: "收起",
  linksLabel: "不会复制的链接",
  /** 来源没有可迁移的启动设置（全跟随来源的全局设置，或单独设置的项都不迁移）。 */
  noSettings: "暂无需要迁移的启动设置，导入后使用全局设置",
  migrated: "将一并迁移",
  ignored: "以下设置不会迁移",
  ignoredLine: (key: string, reason: string) => `${key}：${reason}`,
  unsupported: "以下组件不会导入",
  unsupportedList: (names: readonly string[]) => names.join("、"),
  keepSource: "导入将复制实例文件，其他启动器中的原实例保持不变。",
  previewFailed: "无法读取此实例",

  /** 迁移的设置项。版本隔离不在其中：导入的实例一律隔离，来源的这一项不用。 */
  field: {
    memory_mb: "最大内存",
    java: "Java",
    jvm_args: "JVM 参数",
    resolution: "窗口大小",
    fullscreen: "全屏",
    description: "介绍",
  } satisfies Readonly<Record<Exclude<SettingField, "isolation">, string>>,
  memory: (mb: number) => formatMemory(mb),
  resolution: (width: number, height: number) => `${width} × ${height}`,
  fullscreen: (on: boolean) => (on ? "开启" : "关闭"),

  footNote: (launcher: string, mcVersion: string, loader: string) => `${launcher} · ${mcVersion} · ${loader}`,
  back: "返回",
  submit: "导入为新实例",
  started: (name: string) => `已开始导入「${name}」`,
  startedBody: "进度见下载任务",
  offline: "无网络连接",
  offlineBody: "导入需要下载游戏本体与加载器。请在网络恢复后导入",
} as const;
