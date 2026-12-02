// 升级游戏版本弹窗的文案。跨页面共用的说法（拦截项原因、加载器名、版本写法、动作失败标题）取自 copy/flows，这里只放弹窗私有的部分。

import { LOADER_NAME, versionWithLoader } from "../../copy/flows";
import { formatBytes } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { ModMigrationDto } from "../../state/queries/clone-upgrade";

type MigrationKind = ModMigrationDto["kind"];

/** 实例当前的游戏版本与加载器；读不出游戏版本为 null。探测到加载器却读不出版本号时只写加载器名。 */
export function currentVersionLabel(mcVersion: string | null, loader: LoaderKind, loaderVersion: string | null): string | null {
  if (mcVersion === null) return null;
  if (loader !== "vanilla" && loaderVersion === null) return `${mcVersion} · ${LOADER_NAME[loader]}`;
  return versionWithLoader(mcVersion, loader, loaderVersion, " · ");
}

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
  manifestError: "无法读取游戏版本列表",
  loaderVersionsError: "无法读取加载器版本",
  downgrade: "降级可能损坏存档。",

  modeLabel: "升级方式",
  onCopy: "在副本上升级",
  onCopyHint: "先复制此实例，再升级副本。原实例保持不变。",
  copyName: "副本名称",
  /** 副本的默认名称，重名时由 defaultInstanceName 追加序号。 */
  defaultCopyName: (name: string) => `${name} 副本`,
  backup: (count: number, bytes: number) => (count === 0 ? "此实例暂无存档，将直接就地升级。" : `将先备份 ${count} 个存档（约 ${formatBytes(bytes)}），再就地升级。`),
  /** 预检还没回来，不知道有几个存档。 */
  backupPending: "将先备份每个存档，再就地升级。",
  extras: "资源包、光影与数据包不随升级更新。",
  modpack: "升级后将无法按整合包更新。",

  modsLabel: "Mod",
  checking: "正在检查 Mod 的可用版本…",
  previewError: "升级检查失败",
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
} as const;
