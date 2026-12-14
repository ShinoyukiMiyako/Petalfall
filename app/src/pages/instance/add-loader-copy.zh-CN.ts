// 为原版实例安装加载器弹窗文案的简体中文源表。加载器名、拦截项原因与动作失败标题取自 copy/，加载器版本的选项写法与读取失败的说法取自升级弹窗。
// 带着共用存档转隔离的几句（共用存档列表、哪些一并复制、哪些不会）升级弹窗也用。

import { formatBytes } from "../../domain/format";

export const ADD_LOADER_COPY = {
  title: "安装加载器",
  subtitle: (name: string, mcVersion: string) => `「${name}」· 游戏版本 ${mcVersion}`,
  /** 入口按钮。 */
  action: "安装加载器",
  /** 入口按钮的禁用原因：读不出游戏版本时不知道该装哪一版加载器。 */
  versionUnknown: "无法识别此实例的游戏版本",
  /** 头图上的安装标签：底下是升级任务，标签按玩家做的事说。 */
  installing: (pct: string) => `安装加载器中 ${pct}`,

  loader: "加载器",
  loaderVersion: "加载器版本",
  loaderUnsupported: "不支持此游戏版本",

  /** 被其他实例依赖时原实例装不了加载器，装在副本上：原实例与依赖它的实例都不动。 */
  onCopy: "在副本上安装",
  onCopyHint: "先复制此实例，再为副本安装加载器。原实例保持不变。",

  worldsHint: "安装加载器后，此实例将使用独立的文件夹，不再与其他实例共用存档。请勾选要复制到此实例的存档，游戏目录中的原存档保持不变。",
  /** 先复制再升级或安装时，转成隔离的是副本。 */
  worldsHintCopy: "副本将使用独立的文件夹，不再与其他实例共用存档。请勾选要复制到副本的存档，游戏目录中的原存档保持不变。",
  noWorlds: "游戏目录中暂无存档。",
  carriedSettings: "游戏设置（键位、视距等）、服务器列表与 OptiFine 设置将一并复制。",
  /** 转隔离只带存档与设置文件，其余要玩家自己搬：说在前面，免得切换后才发现资源包与光影不见了。 */
  notCarried: "共用文件夹里的 Mod、资源包、光影与 config 不会复制。",
  worldsError: (reason: string) => `无法读取存档列表：${reason}`,
  backup: (count: number, bytes: number) => (count === 0 ? "此实例暂无存档，无需备份。" : `安装前将先备份 ${count} 个存档（约 ${formatBytes(bytes)}）。`),
  /** 检查还没回来，不知道有几个存档。 */
  backupPending: "安装前将先备份每个存档。",
  modpack: "安装后将无法按整合包更新。",

  checking: "正在检查…",
  checkError: (reason: string) => `检查失败：${reason}`,
  blockedTitle: "当前无法安装加载器",
  retry: "重试",

  cancel: "取消",
  confirm: "安装",
  needLoader: "请选择加载器",
  loadingVersions: "正在读取加载器版本",
  versionsFailed: "无法读取加载器版本。请重试后再安装",
  checkingReason: "正在检查",
  checkFailedReason: "检查失败。请重试后再安装",
  worldsLoadingReason: "正在读取存档列表",
  worldsFailedReason: "无法读取存档列表。请重试后再安装",
} as const;
