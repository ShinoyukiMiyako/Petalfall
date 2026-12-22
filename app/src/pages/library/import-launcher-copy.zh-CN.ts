// 「从其他启动器导入」弹窗文案的简体中文源表。来源启动器的产品名取 copy/common 的 FOREIGN_LAUNCHER_LABEL，原样显示；
// 失败通知的标题取 FOREIGN_ACTION_ERROR，与写入版本设置的弹窗同一套。

import { FOREIGN_LAUNCHER_LABEL, joinMixed } from "../../copy/common";
import { OFFICIAL_LAUNCHER_NAME as official } from "../../copy/common.zh-CN";
import { formatBytes, formatCount, formatMemory } from "../../domain/format";
import { APP_NAME } from "../../lib/app-info";

const { prism, multimc, modrinth_app: modrinthApp, curseforge } = FOREIGN_LAUNCHER_LABEL;

export const IMPORT_LAUNCHER_COPY = {
  title: "从其他启动器导入",

  /** 列表末尾的一行：PCL、HMCL 的版本直接是实例，不从这里导入，只有版本设置可读。 */
  readSettingsHint: "可读取 PCL、HMCL 在当前游戏目录中保存的版本设置。",
  readSettings: "读取版本设置…",
  pickFolder: "选择文件夹…",
  /** 打开系统选择文件夹对话框失败时的通知标题。 */
  pickFailed: "无法打开文件夹选择",
  readingFolder: (path: string) => `正在读取 ${path}…`,
  /** 用户选的文件夹认出了来源，里面却一个实例也没有。 */
  folderEmpty: "此文件夹中暂无实例",
  /** 用户选的是 PCL、HMCL 这类启动器的游戏目录：其中的版本切换游戏目录后直接是实例，不从这里导入。按钮去设置页的游戏目录。 */
  gameDirTitle: "此文件夹是其他启动器的游戏目录",
  gameDirBody: (path: string) => `请在「游戏目录」中切换到或添加 ${path}，其中的版本将直接作为实例显示，无需导入。`,
  /** 用户选的是落樱当前的游戏目录：其中的版本已在实例库里，没有去处可给。 */
  currentGameDirTitle: `此文件夹已是${APP_NAME}的当前游戏目录`,
  currentGameDirBody: "其中的版本已显示在实例库中，无需导入。",
  /** 用户选的是设置里已添加、此刻没在用的游戏目录：切换过去即可，按钮同样去设置页的游戏目录。 */
  addedGameDirTitle: `此文件夹已是${APP_NAME}的游戏目录`,
  addedGameDirBody: (path: string) => `请在「游戏目录」中切换到 ${path}，其中的版本将直接作为实例显示，无需导入。`,
  goGameDir: "前往游戏目录",
  scanningLabel: "正在查找其他启动器的实例",
  retry: "重试",
  emptyTitle: "暂无可导入的实例",
  emptyBody: `未在默认位置找到 ${prism}、${multimc}、${modrinthApp}、${curseforge} 或${official}的实例。请选择其他启动器或实例所在的文件夹。`,
  /** 官方启动器的名称以汉字结尾，Prism Launcher 这类以字母结尾，空格按两边的字补。 */
  instancesLabel: (launcher: string) => joinMixed(launcher, "中的实例"),
  instanceMeta: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
  partialTag: "部分组件不导入",
  /** 读不出的一行，标题已指认实例；导入不了的原因只有原因那一段（不再带「无法导入」与路径），接在前缀后面。 */
  broken: (reason: string) => `无法读取：${reason}`,

  /** 官方启动器一组的说明：来源里只有安装配置，没有实例。 */
  profilesHint: "每个安装配置将导入为一个实例。",
  /** 安装配置没有名字时（官方启动器默认的两个就没有）按所选的版本称呼。 */
  profileTitle: { latest_release: "最新版本", latest_snapshot: "最新快照", custom: "未命名的安装配置" },
  profileMeta: (mcVersion: string, loader: string, folder: string) => `${mcVersion} · ${loader} · ${folder}`,
  /** 安装配置没有另设游戏文件夹，用的是 .minecraft 本身。 */
  defaultFolder: "默认游戏文件夹",
  next: "下一步",
  /** 一个也没勾选时「下一步」置灰的原因。 */
  nextNeedsPick: "请先勾选要导入的实例",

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

  /** 确认页：勾选的安装配置里有共用同一个游戏文件夹的。 */
  sharedNote: "多个安装配置共用同一个游戏文件夹时，存档只随其中最近游玩的那个导入，其余实例不复制存档；Mod、资源包与设置每个实例各复制一份。",
  gameFolder: (path: string) => `游戏文件夹：${path}`,
  savesHere: (others: readonly string[]) => `与${others.map((n) => `「${n}」`).join("、")}共用游戏文件夹，存档随此实例导入`,
  savesElsewhere: (owner: string) => `存档随「${owner}」导入，此实例不复制存档`,
  latest: (snapshot: boolean, version: string) => `此安装配置使用${snapshot ? "最新快照" : "最新版本"}，将按当前的 ${version} 导入`,
  keepProfiles: `导入将复制游戏文件夹中的文件，${official}中的安装配置与原文件保持不变。`,

  /** 迁移的设置项的取值；项名取 copy/common 的 FOREIGN_SETTING_FIELD_LABEL。 */
  memory: (mb: number) => formatMemory(mb),
  resolution: (width: number, height: number) => `${width} × ${height}`,
  fullscreen: (on: boolean) => (on ? "开启" : "关闭"),

  footNote: (launcher: string, mcVersion: string, loader: string) => `${launcher} · ${mcVersion} · ${loader}`,
  back: "返回",
  submit: "导入为新实例",
  /** 勾选了几个实例时：来自哪几家启动器；共几个写在旁边的提交按钮上。 */
  batchFootNote: (launchers: readonly string[]) => launchers.join("、"),
  submitMany: (n: number) => `导入为 ${n} 个实例`,
  started: (name: string) => `已开始导入「${name}」`,
  startedMany: (n: number) => `已开始导入 ${n} 个实例`,
  startedBody: "进度见下载任务",
  offline: "无网络连接",
  offlineBody: "导入需要下载游戏本体与加载器。请在网络恢复后导入",
} as const;
