// 新建实例流程文案的简体中文源表。只放文字：字符串，或只做插值的函数。加载器名、名称校验错误、通知标题这类跨处共用的从 copy/ 引用。

import { joinMixed, LOADER_NAME, SLOW_LOADING_HINT } from "../../copy/common";
import type { ReleaseType } from "../../domain/adapt";
import { formatBytes, formatRelative } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { StepId } from "./model";

export const STEP_LABEL: Readonly<Record<StepId, string>> = {
  name: "名称",
  version: "游戏版本",
  loader: "加载器",
  loaderVersion: "加载器版本",
  cover: "外观",
  confirm: "确认",
};

export const RELEASE_TYPE_LABEL: Readonly<Record<ReleaseType, string>> = {
  release: "正式版",
  snapshot: "快照",
  old: "远古",
};

export const LOADER_DESCRIPTION: Readonly<Record<LoaderKind, string>> = {
  vanilla: "不安装加载器，纯净的原版体验",
  fabric: "轻量、适配新版本快，性能优化类 Mod 最多",
  quilt: "Fabric 的分支，可安装大部分 Fabric Mod",
  forge: "历史最久，旧版本与大型整合包的首选",
  neoforge: "Forge 的继任者，新版本大型 Mod 的主力",
};

const listNames = (loaders: readonly LoaderKind[]) => loaders.map((k) => LOADER_NAME[k]).join("、");

export const CREATE_COPY = {
  importLocal: "导入本地整合包…",
  subscribe: "通过链接订阅整合包…",
  importLauncher: "从其他启动器导入…",
  pickFailed: "无法打开文件选择对话框",
  title: "新建实例",
  subtitle: (index: number, total: number, step: StepId) => `第 ${index} 步，共 ${total} 步 · ${STEP_LABEL[step]}`,
  stepsLabel: "新建步骤",
  untitled: "未命名实例",
  skippedValue: "原版无需选择",
  previewMeta: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null) =>
    loaderVersion === null ? `${mcVersion} · ${LOADER_NAME[loader]}` : `${mcVersion} · ${LOADER_NAME[loader]} ${loaderVersion}`,

  hintEnter: "按",
  hintEnterAfter: "继续",
  hintEsc: "Esc 可随时关闭，已填写的内容将不会保存",
  cancel: "取消",
  back: "上一步",
  next: "下一步",
  create: "创建并开始安装",
  creating: "正在创建…",

  name: {
    title: "为实例命名",
    body: "名称将显示在侧栏与实例库中，并用作实例文件夹的名称。",
    label: "实例名称",
    placeholder: "例如：周末生存",
    hint: "创建后可在实例详情中随时重命名",
    ideasLabel: "建议名称",
    ideas: ["周末生存", "建筑创造", "和朋友联机", "Mod 尝鲜", "空岛挑战"],
    roadmap: "接下来依次选择游戏版本、加载器与封面。可随时在左侧跳回已完成的步骤。",
  },

  version: {
    title: "选择游戏版本",
    body: "正式版最稳定。快照是下一版本的抢先预览，可能损坏存档。",
    search: "搜索版本号",
    snapshots: "显示快照",
    old: "显示远古版本",
    count: (n: number) => `共 ${n} 个版本`,
    stale: (since: number, now: number) => `当前离线，显示 ${formatRelative(since, now)}缓存的版本列表`,
    latest: "最新",
    released: (at: number, now: number) => `${formatRelative(at, now)}发布`,
    java: (major: number) => `需要 Java ${major}`,
    onlyVanilla: "仅原版",
    supports: (loaders: readonly LoaderKind[]) => `支持 ${listNames(loaders)}`,
    listLabel: "游戏版本",
    noMatch: (query: string) => `未找到名为「${query}」的版本`,
    loadError: "无法获取版本列表",
    loadingLabel: "正在读取版本列表",
    slowLoadingLabel: `正在读取版本列表，${SLOW_LOADING_HINT}`,
  },

  loader: {
    title: "选择加载器",
    body: (mcVersion: string, count: number) => `${mcVersion} 有 ${count} 种可选。如需安装 Mod，请选择加载器。如只游玩原版，请选择「原版」。`,
    listLabel: "加载器",
    missing: (mcVersion: string, loaders: readonly LoaderKind[]) => joinMixed(`${mcVersion} 暂无`, listNames(loaders), "可用。如需使用，请更换游戏版本。"),
    unavailable: (loader: LoaderKind, message: string) => joinMixed("暂时无法获取", LOADER_NAME[loader], `的版本信息：${message}`),
  },

  loaderVersion: {
    title: (loader: LoaderKind) => joinMixed("选择", LOADER_NAME[loader], "版本"),
    body: "默认选择最新的稳定版。个别 Mod 不兼容时，可更换为较早的版本。",
    item: (loader: LoaderKind, version: string) => `${LOADER_NAME[loader]} ${version}`,
    recommended: "推荐",
    beta: "测试版",
    newest: "最新发布",
    betaNote: "抢先体验，可能不稳定",
    older: "较早的稳定版",
    listLabel: (loader: LoaderKind) => joinMixed(LOADER_NAME[loader], "版本"),
    loadError: (loader: LoaderKind) => joinMixed("无法获取", LOADER_NAME[loader], "的版本列表"),
    empty: (loader: LoaderKind, mcVersion: string) => joinMixed(LOADER_NAME[loader], `暂无适配 ${mcVersion} 的版本`),
    emptyBody: "请更换游戏版本或加载器。",
    loadingLabel: "正在读取加载器版本",
  },

  cover: {
    title: "选择封面方块",
    body: "封面将用于实例卡片、侧栏图标与主页的大卡。",
    shuffle: "随机一块",
    listLabel: "封面方块",
  },

  confirm: {
    title: "确认创建",
    body: "确认后将开始下载游戏文件。进度显示在侧栏的实例图标与下载任务中。",
    name: "名称",
    version: "游戏版本",
    versionValue: (mcVersion: string, type: ReleaseType) => `${mcVersion} · ${RELEASE_TYPE_LABEL[type]}`,
    loader: "加载器",
    vanilla: "原版（不安装加载器）",
    cover: "封面",
    java: "Java",
    javaInstalled: (major: number, vendor: string) => `Java ${major} · 已安装（${vendor}）`,
    javaAuto: (major: number) => `需要 Java ${major}，将自动下载`,
    javaManual: (major: number) => `需要 Java ${major}，自动下载已关闭，请在启动前安装`,
    javaUnknown: (reason: string) => `无法确认所需的 Java：${reason}`,
    javaPinnedMismatch: (pinned: number, required: number) => `将使用固定的 Java ${pinned}，此版本需要 Java ${required}`,
    javaPinnedMissing: "将使用固定的默认 Java，但未找到该 Java",
    pinnedLower: (pinned: number) => `设置中固定的 Java ${pinned} 低于要求，此实例启动时将失败。`,
    pinnedHigher: (pinned: number) => `设置中固定的 Java ${pinned} 高于要求，旧版 Forge 与部分 Mod 将直接报错。`,
    pinnedGone: "未找到设置中固定的默认 Java，此实例启动时将失败。",
    // 新实例的「自动选择」跟随全局固定的 Java，改它没用；要绕开只能给这个实例单独指定一个
    pinnedFix: (required: number) => `创建后，请在实例设置中为此实例单独指定 Java ${required}。`,
    pinnedFixDownload: (required: number) => `请先在设置中下载 Java ${required}，创建后在实例设置中为此实例单独指定。`,
    /** 说明块的正文：先说后果，再说出路。 */
    pinnedNote: (effect: string, fix: string) => `${effect}${fix}`,
    download: "预计下载",
    downloadValue: (bytes: number) => `约 ${formatBytes(bytes)}`,
    downloadNoLoader: " · 不含加载器",
    /** 体积读不到，或有文件没标大小、估不准：宁可写估不出也不写一个偏小的数。 */
    downloadUnknown: "无法估计",
    path: "存放位置",
    snapshotWarning: "快照版本可能存在严重问题。请勿在此实例中存放重要存档。",
    openAfter: "创建后打开实例详情",
    starter: {
      groupLabel: "开局选项",
      template: "沿用默认设置（键位、视距、服务器列表）",
      /** 默认设置的来源；文件是手放进数据目录的、没有记录时说来源不明。 */
      templateFrom: (source: string | null, savedAt: number | null, now: number) =>
        source === null ? "取自数据目录中的默认设置" : savedAt === null ? `取自「${source}」` : `取自「${source}」，${formatRelative(savedAt, now)}保存`,
      templateBlocked: {
        loading: "正在读取默认设置…",
        disabled: "新建实例时沿用默认设置已关闭。可在「设置 · 游戏」中开启。",
        empty: "暂无默认设置。可在任一实例的设置中保存为默认设置。",
        shared: "此实例与其他未隔离的实例共用 .minecraft 中的设置，无法使用默认设置。",
      },
      templateUnreadable: (message: string) => `无法读取默认设置：${message}`,
      api: (name: string) => `同时安装 ${name}`,
      apiNote: (loader: LoaderKind) => `大多数 ${LOADER_NAME[loader]} Mod 都需要它`,
      apiMissing: (name: string, mcVersion: string) => `${name} 暂无适配 ${mcVersion} 的版本`,
      apiNotFound: (name: string) => `Modrinth 上未找到 ${name}`,
      optifine: "同时安装 OptiFine（高清修复）",
      /** 能装时说明装哪一版：原版单独安装，Forge 与 NeoForge 时作为 Mod 放进 mods。 */
      optifineNote: (label: string, asMod: boolean) => (asMod ? `将安装 ${label}，作为 Mod 放入 mods 文件夹` : `将安装 ${label}`),
      optifineNone: (mcVersion: string) => `OptiFine 暂无适配 ${mcVersion} 的正式版`,
      optifineLoaderUnsupported: (mcVersion: string, loader: LoaderKind) => `适配 ${mcVersion} 的 OptiFine 不支持与 ${LOADER_NAME[loader]} 一起安装`,
      optifineLoaderNewer: (loader: LoaderKind, version: string) => `OptiFine 不支持 ${LOADER_NAME[loader]} ${version}。请在「${STEP_LABEL.loaderVersion}」一步选择更新的版本`,
      /** 组合标签里只数能装的项：1、2 项全写出来，3 项及以上写前两个加总数。 */
      performance: (names: readonly string[]) =>
        names.length === 0
          ? "安装性能优化组合"
          : names.length <= 2
            ? `安装性能优化组合（${names.join("、")}）`
            : `安装性能优化组合（${names.slice(0, 2).join("、")} 等 ${names.length} 个）`,
      names: (names: readonly string[]) => names.join("、"),
      /** 缺项的说明，按原因各一句（见 copy.ts 的 starterMissingLines）：没有这个版本的、平台上已经找不到的，都不会装上。 */
      missingVersion: (names: readonly string[], mcVersion: string) => `${names.join("、")} 尚未适配 ${mcVersion}，将不会安装`,
      missingProject: (names: readonly string[]) => `Modrinth 上未找到 ${names.join("、")}，将不会安装`,
      noneAvailable: (mcVersion: string) => `这些 Mod 都尚未适配 ${mcVersion}`,
      loading: "正在查询可安装的版本…",
      loadError: (message: string) => `无法查询可安装的版本：${message}`,
      footnote: "勾选的 Mod 将在实例安装完成后下载，在下载任务中占一行。未能安装不影响实例本身。",
    },
    autoPin: "新实例将自动固定到侧栏",
    pinFull: "侧栏已固定 5 个实例，新实例将不会自动固定",
    failed: "无法创建实例",
  },

  started: (name: string) => `已开始安装「${name}」`,
  startedBody: "进度显示在侧栏图标与下载任务中",

  discard: {
    title: "放弃新建实例？",
    body: "已填写的内容将不会保留。",
    confirm: "放弃",
    cancel: "继续填写",
  },

  retry: "重试",
} as const;
