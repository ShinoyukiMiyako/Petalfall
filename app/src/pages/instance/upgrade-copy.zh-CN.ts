// 升级游戏版本弹窗文案的简体中文源表。跨页面共用的说法（拦截项原因、加载器名、动作失败标题）取自 copy/，这里只放弹窗私有的部分。

import { formatBytes } from "../../domain/format";
import type { ModMigrationDto } from "../../state/queries/clone-upgrade";

type MigrationKind = ModMigrationDto["kind"];

export const UPGRADE_COPY = {
  title: "升级游戏版本",
  subtitle: (name: string, current: string | null) => (current === null ? `「${name}」` : `「${name}」· 当前版本 ${current}`),

  targetLabel: "目标版本",
  gameVersion: "游戏版本",
  loader: "加载器",
  loaderVersion: "加载器版本",
  showSnapshots: "显示快照",
  currentOption: (id: string) => `${id}（当前）`,
  loaderUnsupported: "不支持所选游戏版本",
  recommendedOption: (version: string) => `${version}（推荐）`,
  betaOption: (version: string) => `${version}（测试版）`,
  reading: "正在读取…",
  manifestError: (reason: string) => `无法读取游戏版本列表：${reason}`,
  loaderVersionsError: (reason: string) => `无法读取加载器版本：${reason}`,
  downgrade: "降级可能损坏存档。",

  modeLabel: "升级方式",
  onCopy: "在副本上升级",
  onCopyHint: "先复制此实例，再升级副本。原实例保持不变。",
  copyName: "副本名称",
  backup: (count: number, bytes: number) => (count === 0 ? "此实例暂无存档，将直接就地升级。" : `将先备份 ${count} 个存档（约 ${formatBytes(bytes)}），再就地升级。`),
  /** 预检还没回来，不知道有几个存档。 */
  backupPending: "将先备份每个存档，再就地升级。",
  extras: "资源包、光影与数据包不随升级更新。",
  modpack: "升级后将无法按整合包更新。",

  /** 实例不隔离时，升级前先带着勾选的共用存档转成隔离。在副本上升级时的说法见 ADD_LOADER_COPY.worldsHintCopy。 */
  worldsLabel: "存档",
  worldsHint: "升级后，此实例将使用独立的文件夹，不再与其他实例共用存档。请勾选要复制到此实例的存档，游戏目录中的原存档保持不变。",

  modsLabel: "Mod",
  checking: "正在检查 Mod 的可用版本…",
  previewError: (reason: string) => `升级检查失败：${reason}`,
  retry: "重试",
  blockedTitle: "当前无法升级",
  noMods: "此实例暂无 Mod。",
  group: {
    migrate: "将更新",
    keep: "保持不变",
    unadapted: "未适配",
    unidentified: "无法识别",
    lookup_failed: "查询失败",
  } satisfies Readonly<Record<MigrationKind, string>>,
  groupTitle: (label: string, count: number) => `${label} · ${count}`,
  groupHint: {
    keep: "已安装的版本适用于目标版本。",
    unadapted: "暂无适用于目标版本的版本。",
    unidentified: "来源未知，无法查询目标版本。",
  },
  unverified: "未核实",
  unverifiedHint: "标有「未核实」的版本未在平台上注明支持目标游戏版本与加载器。",
  /** 换了游戏版本时 mods 里的 OptiFine 那一行：它只能在原来的游戏版本上运行。 */
  optifineMeta: (mcVersion: string) => `请另行安装适用于 ${mcVersion} 的 OptiFine`,
  disabledTag: "已停用",
  versionChange: (from: string | null, to: string) => (from === null ? `更新到 ${to}` : `${from} → ${to}`),
  choice: { update: "更新", disable: "停用", keep: "保留" },
  choiceLabel: (name: string) => `「${name}」的处理方式`,

  cancel: "取消",
  confirm: "升级",
  needVersion: "请选择游戏版本",
  needLoader: "请选择加载器",
  loadingLoaderVersions: "正在读取加载器版本",
  loaderVersionsFailed: "无法读取加载器版本。请重试后再升级",
  noLoaderVersions: (loader: string, mcVersion: string) => `暂无适用于 ${mcVersion} 的 ${loader} 版本`,
  checkingReason: "正在检查升级",
  previewFailedReason: "升级检查失败。请重试后再升级",
  worldsLoadingReason: "正在读取存档列表",
  worldsFailedReason: "无法读取存档列表。请重试后再升级",
} as const;
