// 下载任务文案的简体中文源表：状态与类别、任务行标题与详情、分步名、拦截与失败原因、任务通知。
// 只放文字：字符串，或只做插值的函数。按错误码、种类与状态挑句子的逻辑在 tasks.ts。

import { formatBytes } from "../domain/format";
import type { InstallPhase, LoaderKind, TaskKind, TaskStatus } from "../domain/types";
import type { BaseConflictReason, TemplateSkipReason } from "../ipc/instances";
import { APP_NAME } from "../lib/app-info";
import { joinMixed } from "./common";
import { optifineLabel, versionWithKnownLoader, versionWithLoader } from "./loader-version";

// ---------------------------------------------------------------- 下载任务

export const TASK_STATUS_LABEL: Readonly<Record<TaskStatus, string>> = {
  queued: "排队中",
  running: "下载中",
  paused: "已暂停",
  done: "已完成",
  failed: "失败",
  cancelled: "已取消",
};

/** 这几类运行时在本地读写，不是在下载。 */
export const LOCAL_RUNNING_LABEL: Readonly<Partial<Record<TaskKind, string>>> = {
  modpack_export: "打包中",
  world_backup: "打包中",
  world_restore: "恢复中",
  instance_move: "移动中",
  instance_clone: "复制中",
  world_import: "导入中",
  world_copy: "复制中",
};

/** 任务类别标签。修复任务补的是游戏文件，归在「游戏」名下；备份、导出、恢复、导入与复制存档都归在「存档」名下。 */
export const TASK_KIND_LABEL: Readonly<Record<TaskKind, string>> = {
  game: "游戏",
  loader: "加载器",
  mod: "Mod",
  modpack: "整合包",
  java: "Java",
  resourcepack: "资源包",
  shader: "光影",
  datapack: "数据包",
  world: "地图",
  repair: "游戏",
  world_backup: "存档",
  world_restore: "存档",
  modpack_export: "导出",
  instance_move: "移动",
  instance_clone: "复制",
  instance_upgrade: "升级",
  world_import: "存档",
  world_copy: "存档",
};

/** 任务详情里写实例名的写法。改名时 tasks.ts 的 renamedDetail 靠这对引号认出句子里的实例名，换写法要连那边一起改。 */
const instanceMention = (name: string): string => `「${name}」`;

export const TASK_TEXT = {
  createTitle: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null, optifine: string | null) =>
    `安装 ${versionWithLoader(mcVersion, loader, loaderVersion, " + ")}${optifine === null ? "" : ` + ${optifineLabel(optifine)}`}`,
  createDetail: (name: string) => `新实例${instanceMention(name)}`,
  modpackTitle: (name: string) => `导入整合包 ${name}`,
  subscribeTitle: (name: string) => `订阅整合包 ${name}`,
  modpackDetail: (version: string, modCount: number | null) => (modCount === null ? version : `${version} · ${modCount} 个 Mod`),
  /** 整合包的就地更新、回滚与处理中断：标题只写整合包名（已过滤），实例名写在详情里，改名时 renamedDetail 照常替换。 */
  modpackUpdateTitle: (pack: string) => `更新整合包 ${pack}`,
  modpackRollbackTitle: (pack: string) => `回滚整合包 ${pack}`,
  modpackResumeTitle: (pack: string) => `继续整合包 ${pack} 中断的操作`,
  modpackRevertTitle: (pack: string) => `回到整合包 ${pack} 中断前的版本`,
  modpackAdoptTitle: (pack: string) => `改用整合包 ${pack} 的配置`,
  /** 中断的是改用配置时的「回到中断前的版本」：版本没换过，换回的是改用之前的配置。 */
  modpackAdoptRevertTitle: (pack: string) => `回到改用整合包 ${pack} 的配置之前`,
  /** 改用配置不换版本：只写当前版本。 */
  modpackAdoptDetail: (version: string, instance: string) => `${version} · ${instanceMention(instance)}`,
  modpackUpdateDetail: (from: string, to: string, instance: string) => `${from} → ${to} · ${instanceMention(instance)}`,
  repairTitle: (name: string) => `补全「${name}」的游戏文件`,
  reinstallLoaderTitle: (name: string) => `重新安装「${name}」的加载器`,
  /**
   * 只靠主类探测到的加载器读不出版本号：有几个写几个，这时修复入口不能因为一句详情而走不通。optifine 是实例装着的 OptiFine
   * 版本号（HD_U_I6 这样的写法），单独安装 OptiFine 的实例只写游戏版本的话看不出装回的是什么；没有时为 null。
   */
  repairDetail: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null, optifine: string | null) =>
    `${versionWithKnownLoader(mcVersion, loader, loaderVersion)}${optifine === null ? "" : ` · ${optifineLabel(optifine)}`}`,
  /** 损坏到连游戏版本都读不出来的实例。 */
  repairDetailUnknown: "无法读取游戏版本",
  installTitle: (name: string) => `安装 ${name}`,
  installDetail: (instance: string, dependencies: number) =>
    dependencies > 0 ? `到${instanceMention(instance)}，含 ${dependencies} 个前置` : `到${instanceMention(instance)}`,
  /** 数据包装进存档：存档名不加引号，改名时 renamedDetail 不会把与实例同名的存档名也换掉。 */
  installWorldDetail: (instance: string, world: string) => `到${instanceMention(instance)} · 存档 ${world}`,
  /** 资源标签上的「另装」：换不下旧文件，在旁边另放一份新版本，标题按安装写，详情只写装上的版本。 */
  installVersionDetail: (version: string, instance: string) => `${version} · ${instanceMention(instance)}`,
  updateTitle: (modName: string) => `更新 ${modName}`,
  updateDetail: (from: string, to: string, instance: string) => `${from} → ${to} · ${instanceMention(instance)}`,
  /** Mod 页「更换版本…」选定版本后的任务；详情与更新同用 updateDetail。 */
  switchTitle: (modName: string) => `更换 ${modName} 的版本`,
  updateAllTitle: (count: number) => `更新 ${count} 个 Mod`,
  updateAllDetail: instanceMention,
  /** 更新任务的详情后面跟上没有照办的前置：通知会消失，这里留一份全文。 */
  updateDetailWithDeps: (detail: string, deps: string) => `${detail} · ${deps}`,
  /** 新实例就绪后接着装的开局 Mod（一个组合任务）。 */
  starterTitle: (count: number) => `安装 ${count} 个开局 Mod`,
  starterDetail: instanceMention,
  /** Mod 页依赖检查里的「安装缺少的前置」：对缺前置的几个 Mod 各重装一次当前版本，只补它们缺的前置（一个组合任务）。 */
  depRepairTitle: "安装缺少的前置",
  depRepairDetail: (instance: string, count: number) => `为${instanceMention(instance)}中 ${count} 个 Mod 安装缺少的前置`,
  javaTitle: (major: number) => `下载 Java ${major}`,
  /** 发现页的「另存为…」：把一个资源文件存到玩家选的文件夹，不装进实例。 */
  saveTitle: (name: string) => `下载 ${name}`,
  saveDetail: (folder: string) => `保存到 ${folder}`,
  javaDetailPending: "Mojang 运行时 · 手动",
  javaDetail: (version: string) => `Mojang ${version} · 手动`,
  javaUpdateTitle: (major: number) => `更新 Java ${major}`,
  javaUpdateDetailPending: "Mojang 运行时 · 更新",
  javaUpdatedDetail: (version: string) => `Mojang ${version} · 已更新`,
  /** 新版本已下载，旧版本正被使用，留到下次更新时替换。 */
  javaUpdateDeferredDetail: (version: string) => `Mojang ${version} · 等待替换`,
  javaCurrentDetail: (version: string) => `Mojang ${version} · 已是最新版本`,
  backupTitle: (world: string) => `备份「${world}」`,
  exportWorldTitle: (world: string) => `导出「${world}」`,
  restoreTitle: (world: string) => `恢复「${world}」`,
  /** 导入、复制存档：只有一个时写存档名，几个时写个数。 */
  importWorldsTitle: (names: readonly string[]) => (names.length === 1 ? `导入存档「${names[0]}」` : `导入 ${names.length} 个存档`),
  copyWorldsTitle: (names: readonly string[]) => (names.length === 1 ? `复制「${names[0]}」` : `复制 ${names.length} 个存档`),
  /** 复制到别的实例时写清从哪到哪；两个实例名都按实例称呼写，改名时都能被认出来。 */
  copyWorldsDetail: (from: string, to: string) => (from === to ? instanceMention(from) : `${instanceMention(from)} → ${instanceMention(to)}`),
  switchIsolationTitle: "切换版本隔离",
  /** 备份、导出与恢复任务的详情：存档属于哪个实例。 */
  backupDetail: instanceMention,
  /** 导出共用存档的备份：不属于哪一个实例。 */
  sharedSavesDetail: "共用存档",
  exportTitle: (name: string) => `导出整合包 ${name}`,
  exportDetail: (version: string, instance: string) => `${version} · ${instanceMention(instance)}`,
  moveTitle: (instance: string) => `移动${instanceMention(instance)}`,
  /** 移动任务的详情：目标目录的显示名与路径。不写实例名，改名时 renamedDetail 不会把与实例同名的目录名也换掉。 */
  moveDetail: (targetName: string, target: string) => `${joinMixed("移至", targetName)} · ${target}`,
  cloneTitle: (instance: string) => `复制${instanceMention(instance)}`,
  /** 复制任务的详情：新实例的名字。改名时 renamedDetail 按实例名替换，新实例被改名也跟着换。 */
  cloneDetail: (newName: string) => `新实例${instanceMention(newName)}`,
  upgradeTitle: (instance: string) => `升级${instanceMention(instance)}`,
  /** Fabric、Quilt 的目标可以不指定加载器版本（后端取推荐版），这时只写加载器名。 */
  upgradeDetail: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null) => `升至 ${versionWithKnownLoader(mcVersion, loader, loaderVersion)}`,
  /** 原版实例的「安装加载器」走升级任务，任务行照玩家做的事写：标题与开始通知一样写装的是哪个加载器。 */
  addLoaderTitle: (instance: string, loader: string) => `为${instanceMention(instance)}安装 ${loader}`,
  /** 游戏版本不变，详情只写装好后的游戏版本与加载器。 */
  addLoaderDetail: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null) => versionWithKnownLoader(mcVersion, loader, loaderVersion),
  queuePosition: (n: number) => `排队中 · 第 ${n} 位`,
  attempt: (k: number) => `第 ${k} 次尝试`,
} as const;

/** 从其他启动器导入的任务行。标题接在「正在」后面也要通顺（见 INSTALL_STAGE_COPY.running）。 */
export const FOREIGN_TASK_TEXT = {
  // 来源启动器的叫法有中文（官方启动器）也有英文，与前后的字按混排规则补空格；实例名前总空一格
  title: (launcher: string, name: string) => `${joinMixed("从", launcher, "导入")} ${name}`,
  detail: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
} as const;

/** 新建、补全、导入、移动、复制与升级实例，导出与就地更新整合包，恢复存档备份的各步；键与后端 InstallPhase::key 一致。「校验游戏文件」与启动阶段表同一说法，「包内自带」与导入预览同一说法。 */
export const INSTALL_PHASE_LABEL: Readonly<Record<InstallPhase, string>> = {
  metadata: "获取版本信息",
  downloads: "下载所需文件",
  // Forge 与 NeoForge 同一时刻只装一个；前面没有在装的时候这一步转眼就过
  loader_queue: "等待前一个 Forge / NeoForge 安装完成",
  loader_processors: "执行加载器安装器",
  optifine_download: "下载 OptiFine",
  // 单独安装时运行 OptiFine 自带的补丁程序，生成它的库文件
  optifine_patch: "安装 OptiFine",
  verify: "校验游戏文件",
  template: "沿用默认设置",
  modpack_download: "下载整合包",
  modpack_read: "读取整合包",
  modpack_overrides: "解压包内自带的文件",
  move_dependencies: "补齐共用的游戏文件",
  move_copy: "复制实例与存档备份",
  move_verify: "校验复制出的文件",
  move_commit: "移入目标游戏目录",
  export_hash: "读取 Mod 文件",
  export_identify: "向 Modrinth 查询 Mod",
  export_pack: "打包文件",
  export_verify: "校验导出的整合包",
  restore_verify: "校验备份",
  restore_extract: "解压备份",
  restore_commit: "放入恢复出的存档",
  modpack_sync_plan: "核对整合包的新版本",
  modpack_sync_fetch: "下载新版本的文件",
  modpack_sync_apply: "替换实例里的文件",
  modpack_sync_restore: "换回上一版的文件",
  modpack_sync_resume: "处理上次中断的更新",
  modpack_sync_adopt: "取出整合包中的配置",
  foreign_read: "读取实例信息",
  foreign_copy: "复制实例文件",
  clone_copy: "复制实例文件",
  clone_commit: "创建新实例",
  upgrade_carry: "复制存档与设置",
  upgrade_backup: "备份存档",
  upgrade_mods: "更新 Mod",
};

/** 分步任务当前在第几步：long 用在横幅这类整句处，short 用在胶囊、任务行这类窄处。 */
export const PHASE_LINE = {
  long: (at: number, count: number, label: string) => `第 ${at} 步，共 ${count} 步：${label}`,
  short: (at: number, count: number, label: string) => `${label} · 第 ${at}/${count} 步`,
} as const;

/**
 * 重试被游戏目录挡住的原因：任务行上重试按钮的置灰说明，与点了重试（含通知上的）之后的报错共用。任务参数只认实例名，
 * 同名实例在别的游戏目录里是另一个实例，所以目录对不上、或者不知道发起于哪个目录时都不重试。
 */
export const RETRY_GAME_DIR_REASON = {
  elsewhere: (dir: string) => `此任务发起于游戏目录 ${dir}，请切换回该目录后重试`,
  unknownOrigin: "此任务记录来自旧版本，缺少发起时的游戏目录，因此不能重试。如有需要，请重新发起",
  currentUnknown: "尚未读取到当前游戏目录，请在读取完成后重试",
} as const;

/**
 * 原样再跑一次结果必然相同的失败，重试被挡住的原因：任务行、发现页的安装面板与实例页的失败说明上重试按钮的置灰说明，与点了
 * 重试之后的报错共用。只说为什么不给重试，不提该换什么：落点撞名的要换实例名（失败原因里写着），其余几种是包本身导入不了，
 * 换实例名没有用，一句话里说不全。
 */
export const RETRY_REPEATS_REASON = "按原样重试将得到相同结果";

/** 几个实例名连写：shown 是写出来的几个，total 是一共几个，多出来的只写总数。 */
const namedList = (shown: readonly string[], total: number): string => {
  const named = shown.map((name) => `「${name}」`).join("");
  return total > shown.length ? `${named}等 ${total} 个` : named;
};

/** 移动完成后要提示的一项，reason 是后端给的原因。 */
export const MOVE_FOLLOW_UP = {
  play_records: (reason: string) => `游玩记录未能随实例移动：${reason}`,
  world_backups: (reason: string) => `存档备份未能随实例移动：${reason}`,
  base_record: (instance: string, reason: string) =>
    `未能从目标游戏目录的依赖版本记录中移除「${instance}」，切换过去后实例库中可能不显示该实例，下次打开${APP_NAME}时将重试：${reason}`,
  cleanup: (path: string, reason: string) => `原位置仍留有 ${path}，未能删除：${reason}`,
  config: (reason: string) => `配置未能保存，下次打开${APP_NAME}时将重新保存：${reason}`,
} as const;

const BASE_CONFLICT_WHY: Readonly<Record<BaseConflictReason, string>> = {
  differs: "但内容不同",
  missing_json: "但缺少版本 JSON",
  unreadable_json: "但版本 JSON 无法解析",
};

/** 目标里挡着一个基底版本的同名目录：先说哪个文件夹、为什么挡（blocked），再接上玩家能怎么处理。 */
export const BASE_CONFLICT = {
  blocked: (path: string, id: string, why: BaseConflictReason) => `目标游戏目录中的文件夹 ${path} 与此实例依赖的版本「${id}」同名，${BASE_CONFLICT_WHY[why]}，无法放入`,
  hasDependents: (blocked: string, shown: readonly string[], total: number) =>
    `${blocked}。目标游戏目录中的实例${namedList(shown, total)}依赖该文件夹运行，无法替换。可改为移至其他游戏目录`,
  listed: (blocked: string) => `${blocked}。该版本显示在目标游戏目录的实例库中，请切换过去重命名或删除后再移动`,
  unused: (blocked: string) => `${blocked}。该文件夹是${APP_NAME}早先留下的依赖版本，未被任何实例使用，也不显示在实例库中。请手动删除或重命名该文件夹后再移动`,
  /** 几个基底各有冲突时连写。 */
  all: (conflicts: readonly string[]) => conflicts.join("。"),
} as const;

/** 拦着一次移动的原因。 */
export const MOVE_BLOCKER = {
  same_directory: "目标与实例当前所在的游戏目录相同",
  target_inside_source: "目标文件夹位于此实例的文件夹内",
  name_taken: "目标游戏目录中已存在同名版本，请先重命名此实例再移动",
  has_dependents: (shown: readonly string[], total: number) => `实例${namedList(shown, total)}依赖此实例，请先移动或删除这些实例`,
  links: (shown: readonly string[], total: number) => {
    const paths = shown.join("、");
    return `实例中有符号链接或目录联接：${total > shown.length ? joinMixed(paths, `等 ${total} 处`) : paths}。复制与删除原件均无法处理此类链接，请先替换为普通文件夹`;
  },
  base_conflict: (bases: readonly string[]) => `目标游戏目录中已存在同名但内容不同的版本：${bases.join("、")}。此实例依赖的版本无法放入`,
  insufficient_space: (needed: string, available: string) => `目标磁盘空间不足：需要 ${needed}，剩余 ${available}`,
  pending: `此实例上次移动中断后尚未收尾。请在两个游戏目录均可访问时重新打开${APP_NAME}以自动收尾`,
  source_changed: "当前游戏目录已更换，请切换回发起移动时的游戏目录后重试",
} as const;

/** 拦着一次复制的原因。 */
export const CLONE_BLOCKER = {
  not_ready: (reason: string) => `实例需要先修复：${reason}`,
  links: "实例文件夹中有符号链接或目录联接，无法复制",
  insufficient_space: (needed: string, available: string) => `磁盘空间不足：需要 ${needed}，可用 ${available}`,
} as const;

/** 拦着一次升级的原因。 */
export const UPGRADE_BLOCKER = {
  not_ready: (reason: string) => `实例需要先修复：${reason}`,
  not_isolated: "此实例未启用版本隔离，Mod 与存档和其他实例共用，无法单独升级",
  has_dependents: (dependents: readonly string[]) => `实例${namedList(dependents, dependents.length)}依赖此实例，无法升级`,
  external_loader: (name: string) => `已安装 ${name}，升级只支持 Fabric、Quilt、Forge 与 NeoForge`,
  current_unknown: (reason: string) => `无法读取当前的游戏版本或加载器：${reason}`,
  same_as_current: "目标与当前版本相同",
} as const;

/** 拦着在原版实例上安装加载器的原因：与升级同一份预检，说到升级的几条换成安装加载器的说法，其余取 UPGRADE_BLOCKER。 */
export const ADD_LOADER_BLOCKER = {
  not_isolated: "此实例未启用版本隔离，Mod 与存档和其他实例共用，无法单独安装加载器",
  has_dependents: (dependents: readonly string[]) => `实例${namedList(dependents, dependents.length)}依赖此实例，无法安装加载器`,
  external_loader: (name: string) => `已安装 ${name}，无法再安装其他加载器`,
} as const;

/** 任务失败原因里能归类的统一说法（行内与通知正文），键取错误码或它的含义。 */
export const FAILURE_REASON = {
  interrupted: `${APP_NAME}关闭时中断`,
  moveInterrupted: `${APP_NAME}关闭时中断，重新打开时已自动收尾：实例已在目标游戏目录，或仍在原处`,
  moveVerifyFailed: "复制出的文件与原件不一致，已放弃本次移动，原件未改动",
  gameDirChanged: "当前游戏目录已更换，请切换回发起任务时的游戏目录后重试",
  networkFailed: "网络连接失败",
  hashMismatch: "下载的文件与官方记录不一致",
  unsafePath: "版本文件中有指向游戏目录以外的路径，已拒绝写入",
  modFileUnsupported: "要安装的文件不是 .jar，当前版本只支持 .jar 格式的 Mod",
  // 官方构建内置密钥，玩家改不了；只有不带密钥的自行构建才会走到下面那条缺密钥的说法
  curseforgeKeyRejected: `无法连接 CurseForge，更新${APP_NAME}后可能恢复`,
  curseforgeKeyMissing: "部分文件只能从 CurseForge 下载。请先设置环境变量 PETALFALL_CURSEFORGE_API_KEY",
  blockedFiles: (count: number) => `有 ${count} 个文件需要到 CurseForge 网页手动下载`,
  unsupportedCompression: "整合包使用了不支持的压缩方式。请使用整合包作者发布的原始文件重试",
  worldInUse: "此存档正被游戏打开",
  worldBackupCorrupt: "备份文件已损坏，无法恢复",
  worldBackupNotFound: "此备份已不存在",
  exportCheckFailed: "导出的文件未通过校验，已删除",
  /** 自托管签名整合包：订阅、同步与发布。 */
  signed: {
    linkInvalid: "订阅链接格式无效。请向服主确认完整链接后重试",
    manifestUnreachable: "无法获取整合包清单。请检查网络连接，或稍后重试",
    manifestInvalid: "整合包清单格式无效，无法应用。请联系服主修正后重试",
    needsNewerLauncher: `此整合包清单需要更新版本的${APP_NAME}，请先更新${APP_NAME}后重试`,
    signatureInvalid: "整合包清单的签名校验未通过，已拒绝应用",
    unknownSigner: "此整合包清单的签名者与当前订阅不匹配，已拒绝应用",
    signerRevoked: "此整合包的签名密钥已被吊销，无法同步。请在整合包卡片中取消订阅",
    previewStale: "整合包清单在确认后已发生变化，请重新核对预览后再订阅",
    hostRefused: "下载地址指向未允许的主机或地址，已拒绝下载",
    notSubscribed: "此实例未订阅签名整合包",
    passphraseWrong: "私钥口令不正确，请重新输入",
    backupRequired: "尚未导出发布密钥备份文件，请先完成备份后再发布",
    backupInvalid: "无法解析发布密钥备份文件，请确认所选文件是否完整",
    keyMismatch: "备份文件中的私钥与当前整合包的签名密钥不匹配",
    publisherExists: "本机已有此整合包标识的发布密钥，请更换整合包标识后重试",
    keyFailed: "生成或解密发布密钥时出错，请重试",
    signerCorrupt: "本机保存的发布私钥已损坏，请从备份文件恢复或用备用密钥换钥后再发布",
    destinationNotEmpty: "发布目标文件夹不为空，请选择空文件夹或新建文件夹",
  },
} as const;

/** 目标实例正在运行时，任务完成 Toast 正文末尾追加。 */
export const NEXT_LAUNCH_SUFFIX = "，下次启动生效";

/** 检查更新没有结果时的通知。认不出来源、设为忽略更新的 Mod 报不出更新，不能说所有 Mod 都是最新。 */
export const ALL_MODS_LATEST = "未发现可用更新";

/** 安装时没有套上默认设置的原因（通知正文）。 */
const TEMPLATE_SKIP_REASON: Readonly<Record<TemplateSkipReason, string>> = {
  disabled: "新建实例时沿用默认设置已在「设置 · 游戏」中关闭",
  empty: "安装时未找到默认设置，可能已被清除",
  shared_working_dir: "此实例与其他未隔离的实例共用 .minecraft 中的设置",
};

/**
 * 新建、导入、补全落地时，发起它的游戏目录已经不是当前目录（通知正文）：实例在那个目录里，跟着要做的事按实例名会落到
 * 当前目录的同名实例上，所以没做。withMissed 的 missed 取下面几句里因此没做的那一句。
 */
export const LANDED_ELSEWHERE = {
  body: (dir: string) => `该实例位于游戏目录 ${dir}，请切换回该目录后启动`,
  withMissed: (dir: string, missed: string) => `该实例位于游戏目录 ${dir}，当前已切换到其他目录，${missed}。请切换回该目录后启动`,
  coverAndPin: "封面与侧栏固定均未设置",
  cover: "封面未设置",
  pin: "未固定到侧栏",
  launch: "未继续启动",
} as const;

/** 升级完成通知正文里的各项数目：写在最前面的一项（first）带上「Mod」。 */
export const UPGRADED_MODS = {
  migrated: (count: number, first: boolean) => (first ? `已更新 ${count} 个 Mod` : `已更新 ${count} 个`),
  disabled: (count: number, first: boolean) => (first ? `已停用 ${count} 个 Mod` : `已停用 ${count} 个`),
  failed: (count: number, first: boolean) => (first ? `${count} 个 Mod 更新失败` : `${count} 个更新失败`),
  all: (parts: readonly string[]) => parts.join("，"),
  none: "Mod 无需改动",
} as const;

/** 几个任务失败的原因不止一种时的通知正文。 */
export const MIXED_REASONS = "原因各不相同";

/** 资源包、光影、数据包落地通知的正文：此刻在不在用、放在哪。换下了旧文件时由 withReplaced 在后面交代去向。 */
export const PACK_LANDED = {
  resourcePackActive: "此资源包已启用",
  resourcePackIdle: "请在实例的「资源」标签中启用",
  shaderActive: (instance: string) => `「${instance}」当前使用此光影`,
  shaderIdle: (instance: string) => `已放入「${instance}」，请进入游戏后在光影列表中选择`,
  datapack: (world: string) => `已放入存档「${world}」`,
  datapackNoWorld: "此实例尚无存档。创建新世界时，请在「数据包」中选择此数据包",
  withReplaced: (state: string) => `${state}。旧文件已移至回收站`,
} as const;

/** 备份完成通知正文里的大小，清掉了旧的自动备份时带上份数。 */
function backupSizeLine(size: number, pruned: number): string {
  return pruned > 0 ? `${formatBytes(size)} · 已清理 ${pruned} 份旧的自动备份` : formatBytes(size);
}

/** 任务通知。正文要按情况挑句子的几条，参数收挑好的正文，挑句子在 tasks.ts。 */
export const TASK_TOAST = {
  ready: (name: string) => ({ title: `「${name}」已安装完成` }),
  readyElsewhere: (name: string, body: string) => ({ title: `「${name}」已就绪`, body }),
  importedElsewhere: (name: string, body: string) => ({ title: `「${name}」已导入`, body }),
  imported: (name: string, modCount: number | null) => (modCount === null ? { title: `「${name}」已导入` } : { title: `「${name}」已导入`, body: `含 ${modCount} 个 Mod` }),
  subscribed: (name: string) => ({ title: `已订阅并创建实例「${name}」` }),
  repaired: (name: string) => ({ title: `「${name}」已修复` }),
  /** 整合包就地更新与回滚完成：标题固定，版本号已过滤。 */
  modpackUpdated: (instance: string, version: string) => ({ title: "整合包已更新", body: `「${instance}」已更新到 ${version}` }),
  modpackRolledBack: (instance: string, version: string) => ({ title: "整合包已回滚", body: `「${instance}」已回到 ${version}` }),
  modpackAdopted: (instance: string, version: string) => ({ title: "已改用整合包的配置", body: `「${instance}」已改用 ${version} 中的配置` }),
  modpackAdoptReverted: (instance: string) => ({ title: "已回到改用整合包的配置之前", body: `「${instance}」已恢复改用之前的配置` }),
  /** 不知道中断的是哪种操作时的收尾：分不出是更新还是回滚，只写做完后的版本。 */
  modpackResolved: (instance: string, version: string) => ({ title: "已处理中断的整合包操作", body: `「${instance}」当前版本为 ${version}` }),
  /** 上面两条的正文后面接上没处理的文件（copy/modpack-sync 的 unlinkedToast）。 */
  modpackBodyWithUnlinked: (body: string, unlinked: string) => `${body}。${unlinked}`,
  loaderReinstalled: (name: string) => ({ title: `「${name}」的加载器已重新安装` }),
  /** 重试「关闭时中断」的新建时，发现它在中断之前已经装完了。 */
  installFinishedBeforeInterrupt: (name: string) => ({ title: `「${name}」已安装完成` }),
  /** dependencies 是实际安装的前置个数；kept 是计划要装、实例里已有同一个 Mod 因而没动的个数。 */
  modInstalled: (mod: string, dependencies: number, kept: number, instance: string) => ({
    title: dependencies > 0 ? `已安装 ${mod} 及 ${dependencies} 个前置` : `已安装 ${mod}`,
    body: kept > 0 ? `安装到「${instance}」，已保留实例中现有的 ${kept} 个前置` : `安装到「${instance}」`,
  }),
  modUpdated: (mod: string, instance: string) => ({ title: `已更新 ${mod}`, body: `「${instance}」· 旧版本已保留，可回滚` }),
  modsUpdated: (count: number, instance: string) => ({ title: `已更新 ${count} 个 Mod`, body: `「${instance}」· 旧版本已保留，可回滚` }),
  modSwitched: (mod: string, version: string, instance: string) => ({ title: `已将 ${mod} 更换为 ${version}`, body: `「${instance}」· 原版本已保留，可回滚` }),
  /** 换上的版本比平台上较新的版本旧、又没锁定：检查更新会再报出来，通知带「锁定此版本」。 */
  modSwitchedBehind: (mod: string, version: string, instance: string) => ({ title: `已将 ${mod} 更换为 ${version}`, body: `「${instance}」· 检查更新时仍将提示较新的版本` }),
  /** 更新不走确认计划：新版本要的必需前置没有照办时，完成通知之后补一条，正文写后端原文。 */
  updateDepsSkipped: (instance: string, notes: readonly string[]) => ({ title: `「${instance}」有 ${notes.length} 个前置需要注意`, body: notes.join("。") }),
  /** 「全部更新」重试时，上一次已经全部换好（或玩家另行更新、移除了），这一次没有要换的。 */
  modsAlreadyLatest: (instance: string) => ({ title: ALL_MODS_LATEST, body: `「${instance}」` }),
  resourcePack: (name: string, body: string) => ({ title: `已安装资源包 ${name}`, body }),
  resourcePackUpdated: (name: string, body: string) => ({ title: `已更新资源包 ${name}`, body }),
  shader: (name: string, body: string) => ({ title: `已安装光影 ${name}`, body }),
  shaderUpdated: (name: string, body: string) => ({ title: `已更新光影 ${name}`, body }),
  datapack: (name: string, body: string) => ({ title: `已安装数据包 ${name}`, body }),
  datapackUpdated: (name: string, body: string) => ({ title: `已更新数据包 ${name}`, body }),
  /** 地图装好后就是一个普通存档：标题写存档的文件夹名，在存档列表里认得出是哪一个。 */
  mapImported: (map: string, folder: string, instance: string) => ({ title: `已导入存档「${folder}」`, body: `来自地图 ${map}，已放入「${instance}」` }),
  java: (major: number) => ({ title: `Java ${major} 已就绪`, body: "需要此 Java 的实例将自动使用" }),
  /** 下载完已固定给某个实例（崩溃诊断里的「下载 Java N」）。 */
  javaPinned: (major: number, instance: string) => ({ title: `Java ${major} 已就绪`, body: `「${instance}」将在下次启动时使用` }),
  /** 通知上要带启动的实例在发起下载时的游戏目录里，当前已换到别的目录：按实例名启动会落到这边的同名实例上，所以不带。 */
  javaElsewhere: (major: number, instance: string, dir: string) => ({ title: `Java ${major} 已就绪`, body: `「${instance}」位于游戏目录 ${dir}，请切换回该目录后启动` }),
  /** 同上，这一次还要把 Java 固定给它，因此没固定上。 */
  javaNotPinned: (major: number, instance: string, dir: string) => ({
    title: `Java ${major} 已就绪`,
    body: `「${instance}」位于游戏目录 ${dir}，当前已切换到其他目录，未为该实例固定此 Java。请切换回该目录后在实例设置中选择 Java ${major}`,
  }),
  javaUpdated: (major: number, version: string) => ({ title: `Java ${major} 已更新到 ${version}` }),
  javaUpdateDeferred: (major: number, version: string) => ({ title: `Java ${major} 正在使用中，暂未更新`, body: `新版本 ${version} 已下载，将在下次更新时替换` }),
  javaCurrent: (major: number) => ({ title: `Java ${major} 已是最新版本` }),
  /** 从任务日志恢复后重试成功、已没有入队时上下文的任务。 */
  finished: (title: string) => ({ title: `已完成：${title}` }),
  failed: (title: string, reason: string) => ({ title: `下载失败：${title}`, body: reason }),
  /** 补全不止下载：还要解压、校验、跑安装器，标题不说下载。安装加载器的标题以加载器名结尾，接「失败」前要补空格。 */
  repairFailed: (title: string, reason: string) => ({ title: joinMixed(title, "失败"), body: reason }),
  /** 导入同样不止下载，还可能没开工就被占用拒绝。名字用实例名，与开始、完成通知一致；任务标题写的是整合包自己的名字。 */
  importFailed: (instance: string, reason: string) => ({ title: `导入「${instance}」失败`, body: reason }),
  exportStarted: (name: string) => ({ title: `已开始导出「${name}」`, body: "进度见下载任务" }),
  /** bundled：打包进文件的 Mod 数；没有时不写正文。 */
  exported: (name: string, bundled: number) =>
    bundled > 0 ? { title: `已导出「${name}」`, body: `${bundled} 个 Mod 已打包进文件。分享前请确认作者允许转载` } : { title: `已导出「${name}」` },
  exportFailed: (title: string, reason: string) => ({ title: `导出失败：${title}`, body: reason }),
  moveStarted: (instance: string) => ({ title: `已开始移动「${instance}」`, body: "进度见下载任务" }),
  moved: (instance: string, targetName: string) => ({ title: `已移至「${targetName}」`, body: `「${instance}」已不在当前游戏目录中` }),
  /** 移动已经完成、有几项没跟过去：完成通知之后补一条，正文逐项写原因。 */
  moveFollowUps: (instance: string, items: readonly string[]) => ({ title: `「${instance}」已移动，有 ${items.length} 项需要注意`, body: items.join("。") }),
  /**
   * 移动完成时还排在队里、挂在这个实例上的任务开始了也做不成，已随之取消：完成通知之后补一条。正文最多显示三行，
   * 怎么办写在任务标题前面，标题多了被截掉的部分到下载任务里看。
   */
  moveQueueCancelled: (instance: string, titles: readonly string[]) => ({
    title: `已取消 ${titles.length} 个排队中的任务`,
    body: `「${instance}」已不在当前游戏目录中，这些任务开始后也将失败。请切换过去后重新发起：${titles.join("、")}`,
  }),
  /** 移动不是下载，失败不并进「n 个下载失败」。 */
  moveFailed: (title: string, reason: string) => ({ title: `${title}失败`, body: reason }),
  cloneStarted: (instance: string) => ({ title: `已开始复制「${instance}」`, body: "进度见下载任务" }),
  cloned: (newName: string) => ({ title: `已复制为「${newName}」`, body: "新实例已加入实例库" }),
  upgradeStarted: (instance: string) => ({ title: `已开始升级「${instance}」`, body: "进度见下载任务" }),
  /** 原版实例安装加载器（游戏版本不变）：同一个升级任务，通知按玩家做的事说。 */
  loaderStarted: (instance: string, loader: string) => ({ title: `已开始为「${instance}」安装 ${loader}`, body: "进度见下载任务" }),
  loaderAdded: (instance: string, loader: string, version: string) => ({ title: `「${instance}」已安装 ${loader} ${version}` }),
  findModsAction: "去发现",
  /** to 是升级后的版本（含加载器）。 */
  upgraded: (instance: string, to: string, body: string) => ({ title: `「${instance}」已升级到 ${to}`, body }),
  reverted: (instance: string) => ({
    title: `已回滚「${instance}」的升级`,
    body: "游戏版本、加载器与 Mod 已恢复到升级前。存档未改动，如需恢复，请在存档备份中选择升级前的备份",
  }),
  switchAction: "切换过去",
  failedMany: (count: number, body: string) => ({ title: `${count} 个下载失败`, body }),
  cancelled: (title: string) => ({ title: `已取消：${title}` }),
  /** 运行中的整合包导入与首次订阅被取消：已下载的文件留在重试位里，再次安装时先取回。 */
  cancelledKeeping: (title: string) => ({ title: `已取消：${title}`, body: "已下载的文件将保留 7 天，期间再次安装此整合包时无需重新下载" }),
  /** 备份、导出、恢复存档的任务失败：它们不是下载，不并进「n 个下载失败」。 */
  worldFailed: (title: string, reason: string) => ({ title: `${title}失败`, body: reason }),
  backupStarted: (world: string) => ({ title: `已开始备份「${world}」`, body: "进度见下载任务" }),
  worldBackedUp: (world: string, size: number, pruned: number) => ({ title: `已备份「${world}」`, body: backupSizeLine(size, pruned) }),
  /** 备份途中切了游戏目录：备份在发起时那个目录里，「查看备份」按实例名跳会跳到这边的同名实例上，所以不带。 */
  worldBackedUpElsewhere: (world: string, size: number, pruned: number, dir: string) => ({
    title: `已备份「${world}」`,
    body: `${backupSizeLine(size, pruned)} · 备份位于游戏目录 ${dir}，请切换回该目录后查看`,
  }),
  worldExported: (world: string, path: string) => ({ title: `已导出「${world}」`, body: path }),
  saveEnqueued: (name: string, folder: string) => ({ title: `已加入下载队列：${name}`, body: `保存到 ${folder}` }),
  /** file：落盘的文件名，文件夹里已有同名的别的文件时带着序号。 */
  saved: (file: string, path: string) => ({ title: `已保存「${file}」`, body: path }),
  worldRestored: (world: string, previousInRecycleBin: boolean) =>
    previousInRecycleBin ? { title: `已恢复「${world}」`, body: "原存档已移至回收站" } : { title: `已恢复「${world}」` },
  /** 从别处找回时实例里已有同名存档文件夹，恢复出的存档另起了文件夹名 dir。 */
  worldRestoredAs: (world: string, dir: string) => ({ title: `已恢复「${world}」`, body: `与现有存档同名，已另存为「${dir}」` }),
  worldsImported: (names: readonly string[]) => ({ title: names.length === 1 ? `已导入存档「${names[0]}」` : `已导入 ${names.length} 个存档` }),
  /** 复制到别的实例时正文写目标实例，通知带「查看」跳过去；复制到本实例只有标题。 */
  worldsCopied: (names: readonly string[], target: string | null) => {
    const title = names.length === 1 ? `已复制「${names[0]}」` : `已复制 ${names.length} 个存档`;
    return target === null ? { title } : { title, body: `已复制到「${target}」` };
  },
  /** 切换版本隔离：复制了存档时正文写复制了哪些，只复制游戏设置或什么都没复制时只有标题。 */
  isolationSwitched: (names: readonly string[]) => {
    const title = "已切换版本隔离";
    if (names.length === 0) return { title };
    return { title, body: names.length === 1 ? `已复制「${names[0]}」` : `已复制 ${names.length} 个存档` };
  },
  viewBackupsAction: "查看备份",
  openContainingAction: "打开所在文件夹",
  duplicate: (name: string) => ({ title: `${name} 已在下载队列中` }),
  starterInstalled: (instance: string, count: number) => ({ title: `已为「${instance}」安装 ${count} 个 Mod` }),
  depRepaired: (instance: string) => ({ title: `「${instance}」缺少的前置已安装完成` }),
  /** 新建时勾了沿用默认设置、安装结果却是跳过：就绪通知之后补一条，正文说原因。 */
  templateSkipped: (instance: string, reason: TemplateSkipReason) => ({ title: `「${instance}」未沿用默认设置`, body: TEMPLATE_SKIP_REASON[reason] }),
  /** 装游戏文件的任务成了、有少量资源文件先放过：完成通知之后补一条。 */
  assetsMissing: (instance: string, count: number) => ({ title: `「${instance}」有 ${count} 个资源文件未下载完`, body: "启动游戏前会自动补全" }),
  /** 要装的 Mod 连同前置都已在实例里，不入队。 */
  alreadyInstalled: (name: string, instance: string) => ({ title: `${name} 已安装在「${instance}」中` }),
  enqueued: (name: string, instances: readonly string[]) => ({
    title: `已加入下载队列：${name}`,
    body: instances.length === 1 ? `安装到「${instances[0]}」` : `安装到 ${instances.length} 个实例，进度见下载任务`,
  }),
  /** 数据包装进几个存档：一个存档一个任务。 */
  enqueuedWorlds: (name: string, worlds: number) => ({ title: `已加入下载队列：${name}`, body: `安装到 ${worlds} 个存档，进度见下载任务` }),
  launchAction: "启动",
  lockVersionAction: "锁定此版本",
  /** 在资源管理器里选中刚生成的文件。 */
  revealAction: "打开所在文件夹",
  retryAction: "重试",
  viewAction: "查看",
} as const;
