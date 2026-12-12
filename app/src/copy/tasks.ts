// 下载任务的文案：状态与类别、任务行标题与详情、分步名、拦截与失败原因、任务通知。

import { formatBytes } from "../domain/format";
import type { InstallPhase, LoaderKind, TaskError, TaskKind, TaskPhase, TaskStatus } from "../domain/types";
import type { CloneBlockerDto, UpgradeBlockerDto } from "../ipc/clone-upgrade";
import type { BaseConflictDto, BaseConflictReason, MoveBlockerDto, MoveFollowUpDto, TemplateSkipReason } from "../ipc/instances";
import { PACK_SIGNED_ERROR } from "../ipc/pack-signed";
import { APP_NAME } from "../lib/app-info";
import { joinMixed, LOADER_LIBRARY_MISSING_REASON, LOADER_NAME } from "./common";
import { DATA_FORMAT_TASK_FAILURE, moveTargetDataFormatUnreadableReason, moveTargetDataTooNewReason } from "./data-format";

// ---------------------------------------------------------------- 下载任务

export const TASK_STATUS_LABEL: Readonly<Record<TaskStatus, string>> = {
  queued: "排队中",
  running: "下载中",
  done: "已完成",
  failed: "失败",
  cancelled: "已取消",
};

/** 这几类运行时在本地读写，不是在下载。 */
const LOCAL_RUNNING_LABEL: Readonly<Partial<Record<TaskKind, string>>> = {
  modpack_export: "打包中",
  world_backup: "打包中",
  world_restore: "恢复中",
  instance_move: "移动中",
  instance_clone: "复制中",
};

/** 一个任务此刻的状态标签：显示任务状态的地方都用它，不直接取 TASK_STATUS_LABEL。 */
export function taskStatusLabel(task: { kind: TaskKind; status: TaskStatus }): string {
  const local = task.status === "running" ? LOCAL_RUNNING_LABEL[task.kind] : undefined;
  return local === undefined ? TASK_STATUS_LABEL[task.status] : local;
}

/** 任务类别标签。修复任务补的是游戏文件，归在「游戏」名下；备份、导出与恢复都归在「存档」名下。 */
export const TASK_KIND_LABEL: Readonly<Record<TaskKind, string>> = {
  game: "游戏",
  loader: "加载器",
  mod: "Mod",
  modpack: "整合包",
  java: "Java",
  resourcepack: "资源包",
  shader: "光影",
  datapack: "数据包",
  repair: "游戏",
  world_backup: "存档",
  world_restore: "存档",
  modpack_export: "导出",
  instance_move: "移动",
  instance_clone: "复制",
  instance_upgrade: "升级",
};

/** 游戏版本连同加载器与它的版本号；原版只有游戏版本。 */
export function versionWithLoader(mcVersion: string, loader: LoaderKind, loaderVersion: string | null, sep: string): string {
  if (loader === "vanilla") return mcVersion;
  if (loaderVersion === null) throw new Error(`加载器 ${loader} 缺少版本号`);
  return `${mcVersion}${sep}${LOADER_NAME[loader]} ${loaderVersion}`;
}

/** 任务详情里写实例名的写法。改名时 renamedDetail 靠它认出句子里的实例名，两边必须是同一种写法。 */
const instanceMention = (name: string): string => `「${name}」`;

export const TASK_TEXT = {
  createTitle: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null) => `安装 ${versionWithLoader(mcVersion, loader, loaderVersion, " + ")}`,
  createDetail: (name: string) => `新实例${instanceMention(name)}`,
  modpackTitle: (name: string) => `导入整合包 ${name}`,
  subscribeTitle: (name: string) => `订阅整合包 ${name}`,
  modpackDetail: (version: string, modCount: number | null) => (modCount === null ? version : `${version} · ${modCount} 个 Mod`),
  /** 整合包的就地更新、回滚与处理中断：标题只写整合包名（已过滤），实例名写在详情里，改名时 renamedDetail 照常替换。 */
  modpackUpdateTitle: (pack: string) => `更新整合包 ${pack}`,
  modpackRollbackTitle: (pack: string) => `回滚整合包 ${pack}`,
  modpackResumeTitle: (pack: string) => `继续整合包 ${pack} 中断的操作`,
  modpackRevertTitle: (pack: string) => `回到整合包 ${pack} 中断前的版本`,
  modpackUpdateDetail: (from: string, to: string, instance: string) => `${from} → ${to} · ${instanceMention(instance)}`,
  repairTitle: (name: string) => `补全「${name}」的游戏文件`,
  reinstallLoaderTitle: (name: string) => `重新安装「${name}」的加载器`,
  /** 只靠主类探测到的加载器读不出版本号：有几个写几个，这时修复入口不能因为一句详情而走不通。 */
  repairDetail: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null) =>
    loader !== "vanilla" && loaderVersion === null ? `${mcVersion} · ${LOADER_NAME[loader]}` : versionWithLoader(mcVersion, loader, loaderVersion, " · "),
  /** 损坏到连游戏版本都读不出来的实例。 */
  repairDetailUnknown: "无法读取游戏版本",
  installTitle: (name: string) => `安装 ${name}`,
  installDetail: (instance: string, dependencies: number) =>
    dependencies > 0 ? `到${instanceMention(instance)}，含 ${dependencies} 个前置` : `到${instanceMention(instance)}`,
  updateTitle: (modName: string) => `更新 ${modName}`,
  updateDetail: (from: string, to: string, instance: string) => `${from} → ${to} · ${instanceMention(instance)}`,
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
  javaDetailPending: "Mojang 运行时 · 手动",
  javaDetail: (version: string) => `Mojang ${version} · 手动`,
  backupTitle: (world: string) => `备份「${world}」`,
  exportWorldTitle: (world: string) => `导出「${world}」`,
  restoreTitle: (world: string) => `恢复「${world}」`,
  /** 备份、导出与恢复任务的详情：存档属于哪个实例。 */
  backupDetail: instanceMention,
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
  upgradeDetail: (mcVersion: string, loader: LoaderKind, loaderVersion: string | null) =>
    loader !== "vanilla" && loaderVersion === null ? `升至 ${mcVersion} · ${LOADER_NAME[loader]}` : `升至 ${versionWithLoader(mcVersion, loader, loaderVersion, " · ")}`,
  /**
   * 实例改名后的详情：只换句子里的实例名。详情是写进任务日志的整句文案，版本号与前置数没有全都留在命令参数里，
   * 重启恢复的任务也没有入队上下文，所以不能按新名字重新生成。
   */
  renamedDetail: (detail: string, from: string, to: string) => detail.split(instanceMention(from)).join(instanceMention(to)),
  queuePosition: (n: number) => `排队中 · 第 ${n} 位`,
  attempt: (k: number) => `第 ${k} 次尝试`,
} as const;

/** 从其他启动器导入的任务行。标题接在「正在」后面也要通顺（见 INSTALL_STAGE_COPY.running）。 */
export const FOREIGN_TASK_TEXT = {
  title: (launcher: string, name: string) => `从 ${launcher} 导入 ${name}`,
  detail: (mcVersion: string, loader: string) => `${mcVersion} · ${loader}`,
} as const;

/** 新建、补全、导入、移动、复制与升级实例，导出与就地更新整合包，恢复存档备份的各步；键与后端 InstallPhase::key 一致。「校验游戏文件」「解压本地库」与启动阶段表同一说法，「包内自带」与导入预览同一说法。 */
export const INSTALL_PHASE_LABEL: Readonly<Record<InstallPhase, string>> = {
  metadata: "获取版本信息",
  loader_profile: "获取加载器信息",
  libraries: "下载游戏本体与库文件",
  assets: "下载资源文件",
  natives: "解压本地库",
  // Forge 与 NeoForge 同一时刻只装一个；前面没有在装的时候这一步转眼就过
  loader_queue: "等待前一个 Forge / NeoForge 安装完成",
  java: "准备 Java",
  loader_installer: "下载加载器安装器",
  loader_libraries: "下载加载器的库文件",
  loader_processors: "执行加载器安装器",
  verify: "校验游戏文件",
  template: "沿用默认设置",
  modpack_download: "下载整合包",
  modpack_read: "读取整合包",
  // 这一步除了下载远程文件，也放入认领过的手动下载文件；全都认领过时一个都不下载
  modpack_files: "获取 Mod 与其他文件",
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
  restore_commit: "替换为恢复出的存档",
  modpack_sync_plan: "核对整合包的新版本",
  modpack_sync_fetch: "下载新版本的文件",
  modpack_sync_apply: "替换实例里的文件",
  modpack_sync_restore: "换回上一版的文件",
  modpack_sync_resume: "处理上次中断的更新",
  foreign_read: "读取实例信息",
  foreign_copy: "复制实例文件",
  clone_copy: "复制实例文件",
  clone_commit: "创建新实例",
  upgrade_backup: "备份存档",
  upgrade_mods: "更新 Mod",
};

/** 分步任务当前在第几步。long 用在横幅这类整句处，short 用在胶囊、任务行这类窄处。 */
export function taskPhaseText(phase: Pick<TaskPhase, "plan" | "index">, form: "long" | "short"): string {
  const key = phase.plan[phase.index];
  if (key === undefined) throw new Error(`步骤下标 ${phase.index} 超出步骤表 ${phase.plan.join()}`);
  const at = phase.index + 1;
  const count = phase.plan.length;
  const label = INSTALL_PHASE_LABEL[key];
  return form === "long" ? `第 ${at} 步，共 ${count} 步：${label}` : `${label} · 第 ${at}/${count} 步`;
}

/** 前端给「上次关闭时中断」的任务用的错误码。 */
export const TASK_INTERRUPTED_CODE = "interrupted";

/**
 * 前端给「上次关闭时中断」的移动任务用的错误码。移动的结局由后端在下次打开时按移动日志收尾（做完或退回原处），
 * 前端不重放它，所以与能重试的 TASK_INTERRUPTED_CODE 分开。
 */
export const MOVE_INTERRUPTED_CODE = "move_interrupted";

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

function namedList(names: readonly string[], limit: number): string {
  const named = names
    .slice(0, limit)
    .map((name) => `「${name}」`)
    .join("");
  return names.length > limit ? `${named}等 ${names.length} 个` : named;
}

/** 移动完成后要提示的一项，reason 是后端原文。 */
function moveFollowUpText(item: MoveFollowUpDto, instance: string): string {
  switch (item.kind) {
    case "play_records":
      return `游玩记录未能随实例移动：${item.reason}`;
    case "world_backups":
      return `存档备份未能随实例移动：${item.reason}`;
    // 记录里还留着这个名字时，实例目录里没有 Mod、存档这些痕迹的实例会被那边的实例库当成依赖版本不列；后端下次打开时
    // 按移动日志再去掉，玩家不用做什么，只是切过去一时找不到它
    case "base_record":
      return `未能从目标游戏目录的依赖版本记录中移除「${instance}」，切换过去后实例库中可能不显示该实例，下次打开${APP_NAME}时将重试：${item.reason}`;
    case "cleanup":
      return `原位置仍留有 ${item.path}，未能删除：${item.reason}`;
    // 实例已经在目标里，没存上的只是配置；下次打开时后端按移动日志补上，玩家不用做什么
    case "config":
      return `配置未能保存，下次打开${APP_NAME}时将重新保存：${item.reason}`;
  }
}

const BASE_CONFLICT_WHY: Record<BaseConflictReason, string> = {
  differs: "但内容不同",
  missing_json: "但缺少版本 JSON",
  unreadable_json: "但版本 JSON 无法解析",
};

/**
 * 目标里挡着一个基底版本的同名目录：哪个文件夹、为什么挡，以及玩家能怎么处理。有实例靠它运行时动不得它；实例库列着的
 * 切过去在界面里处理；不列的是早先落下、没人用的依赖版本，界面里找不到，只能到文件夹里处理。不替玩家删。
 */
function baseConflictText(conflict: BaseConflictDto): string {
  const blocked = `目标游戏目录中的文件夹 ${conflict.path} 与此实例依赖的版本「${conflict.id}」同名，${BASE_CONFLICT_WHY[conflict.reason]}，无法放入`;
  if (conflict.dependents.length > 0) return `${blocked}。目标游戏目录中的实例${namedList(conflict.dependents, 2)}依赖该文件夹运行，无法替换。可改为移至其他游戏目录`;
  if (conflict.listed) return `${blocked}。该版本显示在目标游戏目录的实例库中，请切换过去重命名或删除后再移动`;
  return `${blocked}。该文件夹是${APP_NAME}早先留下的依赖版本，未被任何实例使用，也不显示在实例库中。请手动删除或重命名该文件夹后再移动`;
}

/** 拦着一次移动的原因：预检弹窗逐条列出，执行时被拦下的失败原因也用它。 */
export function moveBlockerReason(blocker: MoveBlockerDto): string {
  switch (blocker.kind) {
    case "same_directory":
      return "目标与实例当前所在的游戏目录相同";
    case "target_inside_source":
      return "目标文件夹位于此实例的文件夹内";
    case "name_taken":
      return "目标游戏目录中已存在同名版本，请先重命名此实例再移动";
    case "has_dependents":
      return `实例${namedList(blocker.dependents, 2)}依赖此实例，请先移动或删除这些实例`;
    case "links": {
      const shown = blocker.paths.slice(0, 3).join("、");
      const listed = blocker.paths.length > 3 ? joinMixed(shown, `等 ${blocker.paths.length} 处`) : shown;
      return `实例中有符号链接或目录联接：${listed}。复制与删除原件均无法处理此类链接，请先替换为普通文件夹`;
    }
    // 较早的任务日志只记了基底的 id
    case "base_conflict":
      return blocker.conflicts === undefined
        ? `目标游戏目录中已存在同名但内容不同的版本：${blocker.bases.join("、")}。此实例依赖的版本无法放入`
        : blocker.conflicts.map(baseConflictText).join("。");
    case "insufficient_space":
      return `目标磁盘空间不足：需要 ${formatBytes(blocker.needed)}，剩余 ${formatBytes(blocker.available)}`;
    case "pending":
      return `此实例上次移动中断后尚未收尾。请在两个游戏目录均可访问时重新打开${APP_NAME}以自动收尾`;
    // 只在执行时出现：任务带着发起时的游戏目录，切换之后重试会被后端拦下，不去动新目录里同名的实例
    case "source_changed":
      return "当前游戏目录已更换，请切换回发起移动时的游戏目录后重试";
    case "data_too_new":
      return moveTargetDataTooNewReason(blocker);
    case "data_format_unreadable":
      return moveTargetDataFormatUnreadableReason(blocker.reason);
  }
}

/** 拦着一次复制的原因：复制弹窗逐条列出，主按钮的禁用原因取第一条。 */
export function cloneBlockerReason(blocker: CloneBlockerDto): string {
  switch (blocker.kind) {
    case "not_ready":
      return `实例需要先修复：${blocker.reason}`;
    case "links":
      return "实例文件夹中有符号链接或目录联接，无法复制";
    case "insufficient_space":
      return `磁盘空间不足：需要 ${formatBytes(blocker.needed)}，可用 ${formatBytes(blocker.available)}`;
  }
}

/** 拦着一次升级的原因：升级弹窗逐条列出，主按钮的禁用原因取第一条。 */
export function upgradeBlockerReason(blocker: UpgradeBlockerDto): string {
  switch (blocker.kind) {
    case "not_ready":
      return `实例需要先修复：${blocker.reason}`;
    case "not_isolated":
      return "此实例未启用版本隔离，Mod 与存档和其他实例共用，无法单独升级";
    case "has_dependents":
      return `实例「${blocker.dependents.join("」「")}」依赖此实例，无法升级`;
    case "external_loader":
      return `已安装 ${blocker.name}，升级只支持 Fabric、Quilt、Forge 与 NeoForge`;
    case "current_unknown":
      return `无法读取当前的游戏版本或加载器：${blocker.reason}`;
    case "same_as_current":
      return "目标与当前版本相同";
  }
}

/** 任务失败原因（行内与 Toast 正文）。能归类的给统一说法，其余用后端原文。 */
export function taskFailureReason(error: TaskError): string {
  switch (error.code) {
    case TASK_INTERRUPTED_CODE:
      return `${APP_NAME}关闭时中断`;
    case MOVE_INTERRUPTED_CODE:
      return `${APP_NAME}关闭时中断，重新打开时已自动收尾：实例已在目标游戏目录，或仍在原处`;
    // 较早的任务日志没有 move_blocker，照后端原文给出
    case "instance_move_blocked":
      return error.move_blocker === undefined ? error.message : moveBlockerReason(error.move_blocker);
    case "instance_move_verify_failed":
      return "复制出的文件与原件不一致，已放弃本次移动，原件未改动";
    // 后端的消息里已是拦着它的那一项的完整说法，任务日志不另存拦截项
    case "instance_clone_blocked":
    case "instance_upgrade_blocked":
    case "upgrade_not_revertible":
      return error.message;
    // 前端重试前已经比对过，后端还是拦下：切换目录与重试撞在了一起
    case "game_dir_changed":
      return "当前游戏目录已更换，请切换回发起任务时的游戏目录后重试";
    case "network_failed":
      return "网络连接失败";
    case "hash_mismatch":
      return "下载的文件与官方记录不一致";
    case "install_unsafe_path":
      return "版本文件中有指向游戏目录以外的路径，已拒绝写入";
    // 主项或前置有一个不是 .jar 就整份不装，是哪个文件在后端原文里
    case "mod_file_unsupported":
      return "要安装的文件不是 .jar，当前版本只支持 .jar 格式的 Mod";
    case "loader_library_missing":
      return LOADER_LIBRARY_MISSING_REASON;
    case "curseforge_key_rejected":
      return "CurseForge 拒绝了下载密钥。请在环境变量 PETALFALL_CURSEFORGE_API_KEY 中设置可用的密钥后重试";
    case "curseforge_key_missing":
      return "部分文件只能从 CurseForge 下载。请先设置环境变量 PETALFALL_CURSEFORGE_API_KEY";
    case "distribution_blocked":
      // 较早的任务日志只存了错误码与原文（原文里列着文件名），没有清单时照原文给出
      return error.blocked_files === undefined ? error.message : `有 ${error.blocked_files.length} 个文件需要到 CurseForge 网页手动下载`;
    case "modpack_unsupported_compression":
      return "整合包使用了不支持的压缩方式。请使用整合包作者发布的原始文件重试";
    case "world_in_use":
      return "此存档正被游戏打开";
    case "world_backup_corrupt":
      return "备份文件已损坏，无法恢复";
    case "world_backup_not_found":
      return "此备份已不存在";
    // 原存档已进回收站、恢复出的副本留在临时目录：两个位置都在后端原文里，统一说法会把它们丢掉
    case "world_restore_incomplete":
      return error.message;
    case "modpack_export_check_failed":
      return "导出的文件未通过校验，已删除";
    case "game_dir_data_too_new":
    case "data_format_unreadable":
      return DATA_FORMAT_TASK_FAILURE[error.code];
    case PACK_SIGNED_ERROR.linkInvalid:
      return "订阅链接格式无效。请向服主确认完整链接后重试";
    case PACK_SIGNED_ERROR.manifestUnreachable:
      return "无法获取整合包清单。请检查网络连接，或稍后重试";
    case PACK_SIGNED_ERROR.manifestInvalid:
      return "整合包清单格式无效，无法应用。请联系服主修正后重试";
    case PACK_SIGNED_ERROR.needsNewerLauncher:
      return `此整合包清单需要更新版本的${APP_NAME}，请先更新${APP_NAME}后重试`;
    case PACK_SIGNED_ERROR.signatureInvalid:
      return "整合包清单的签名校验未通过，已拒绝应用";
    case PACK_SIGNED_ERROR.unknownSigner:
      return "此整合包清单的签名者与当前订阅不匹配，已拒绝应用";
    case PACK_SIGNED_ERROR.signerRevoked:
      return "此整合包的签名密钥已被吊销，无法同步。请在整合包卡片中取消订阅";
    case PACK_SIGNED_ERROR.previewStale:
      return "整合包清单在确认后已发生变化，请重新核对预览后再订阅";
    case PACK_SIGNED_ERROR.hostRefused:
      return "下载地址指向未允许的主机或地址，已拒绝下载";
    case PACK_SIGNED_ERROR.notSubscribed:
      return "此实例未订阅签名整合包";
    case PACK_SIGNED_ERROR.passphraseWrong:
      return "私钥口令不正确，请重新输入";
    case PACK_SIGNED_ERROR.backupRequired:
      return "尚未导出发布密钥备份文件，请先完成备份后再发布";
    case PACK_SIGNED_ERROR.backupInvalid:
      return "无法解析发布密钥备份文件，请确认所选文件是否完整";
    case PACK_SIGNED_ERROR.keyMismatch:
      return "备份文件中的私钥与当前整合包的签名密钥不匹配";
    case PACK_SIGNED_ERROR.publisherExists:
      return "本机已有此整合包标识的发布密钥，请更换整合包标识后重试";
    case PACK_SIGNED_ERROR.keyFailed:
      return "生成或解密发布密钥时出错，请重试";
    case PACK_SIGNED_ERROR.signerCorrupt:
      return "本机保存的发布私钥已损坏，请从备份文件恢复或用备用密钥换钥后再发布";
    case PACK_SIGNED_ERROR.destinationNotEmpty:
      return "发布目标文件夹不为空，请选择空文件夹或新建文件夹";
    default:
      return error.message;
  }
}

/** 目标实例正在运行时，任务完成 Toast 正文末尾追加。 */
export const NEXT_LAUNCH_SUFFIX = "，下次启动生效";

export const ALL_MODS_LATEST = "所有 Mod 均已是最新版本";

/** 安装时没有套上默认设置的原因（通知正文）。 */
const TEMPLATE_SKIP_REASON: Readonly<Record<TemplateSkipReason, string>> = {
  disabled: "新建实例时沿用默认设置已在设置的「游戏」分区关闭",
  empty: "安装时未找到默认设置，可能已被清除",
  shared_working_dir: "此实例与其他未隔离的实例共用 .minecraft 中的设置",
};

/**
 * 新建、导入、补全落地时，发起它的游戏目录已经不是当前目录（通知正文）：实例在那个目录里，跟着要做的事按实例名会落到
 * 当前目录的同名实例上，所以没做。missed 是因此没做的事，没有为 null。
 */
function landedElsewhere(dir: string, missed: string | null): string {
  return missed === null ? `该实例位于游戏目录 ${dir}，请切换回该目录后启动` : `该实例位于游戏目录 ${dir}，当前已切换到其他目录，${missed}。请切换回该目录后启动`;
}

/** 新建、导入落地时目录已换：没写上的封面与侧栏固定。 */
function unsettled(cover: boolean, pin: boolean): string | null {
  if (cover && pin) return "封面与侧栏固定均未设置";
  if (cover) return "封面未设置";
  return pin ? "未固定到侧栏" : null;
}

/**
 * 升级完成通知的正文：按数量拼出更新、停用与更新失败的 Mod 数，第一项带上「Mod」，都为 0 时说无需改动。
 * 更新失败的不写成停用数的一部分：升级前就停用着的更新失败时不计入 disabled。
 */
function upgradedModsLine(migrated: number, disabled: number, failed: number): string {
  const parts: string[] = [];
  const mods = (count: number) => (parts.length === 0 ? `${count} 个 Mod` : `${count} 个`);
  if (migrated > 0) parts.push(`已更新 ${mods(migrated)}`);
  if (disabled > 0) parts.push(`已停用 ${mods(disabled)}`);
  if (failed > 0) parts.push(parts.length === 0 ? `${mods(failed)} 更新失败` : `${mods(failed)}更新失败`);
  return parts.length === 0 ? "Mod 无需改动" : parts.join("，");
}

/** 备份完成通知正文里的大小，清掉了旧的自动备份时带上份数。 */
function backupSizeLine(size: number, pruned: number): string {
  return pruned > 0 ? `${formatBytes(size)} · 已清理 ${pruned} 份旧的自动备份` : formatBytes(size);
}

export const TASK_TOAST = {
  ready: (name: string) => ({ title: `「${name}」已安装完成` }),
  readyElsewhere: (name: string, dir: string, cover: boolean, pin: boolean) => ({ title: `「${name}」已就绪`, body: landedElsewhere(dir, unsettled(cover, pin)) }),
  importedElsewhere: (name: string, dir: string, cover: boolean, pin: boolean) => ({ title: `「${name}」已导入`, body: landedElsewhere(dir, unsettled(cover, pin)) }),
  repairedElsewhere: (name: string, dir: string, reinstalledLoader: boolean, launchAfter: boolean) => ({
    title: reinstalledLoader ? `「${name}」的加载器已重新安装` : `「${name}」已修复`,
    body: landedElsewhere(dir, launchAfter ? "未继续启动" : null),
  }),
  imported: (name: string, modCount: number | null) => (modCount === null ? { title: `「${name}」已导入` } : { title: `「${name}」已导入`, body: `含 ${modCount} 个 Mod` }),
  subscribed: (name: string) => ({ title: `已订阅并创建实例「${name}」` }),
  repaired: (name: string) => ({ title: `「${name}」已修复` }),
  /** 整合包就地更新与回滚完成：标题固定，版本号已过滤。 */
  modpackUpdated: (instance: string, version: string) => ({ title: "整合包已更新", body: `「${instance}」已更新到 ${version}` }),
  modpackRolledBack: (instance: string, version: string) => ({ title: "整合包已回滚", body: `「${instance}」已回到 ${version}` }),
  loaderReinstalled: (name: string) => ({ title: `「${name}」的加载器已重新安装` }),
  /** 重试「关闭时中断」的新建时，发现它在中断之前已经装完了。 */
  installFinishedBeforeInterrupt: (name: string) => ({ title: `「${name}」已安装完成` }),
  modInstalled: (mod: string, dependencies: number, instance: string) => ({
    title: dependencies > 0 ? `已安装 ${mod} 及 ${dependencies} 个前置` : `已安装 ${mod}`,
    body: `安装到「${instance}」`,
  }),
  modUpdated: (mod: string, instance: string) => ({ title: `已更新 ${mod}`, body: `「${instance}」· 旧版本已保留，可回滚` }),
  modsUpdated: (count: number, instance: string) => ({ title: `已更新 ${count} 个 Mod`, body: `「${instance}」· 旧版本已保留，可回滚` }),
  /** 更新不走确认计划：新版本要的必需前置没有照办时，完成通知之后补一条，正文写后端原文。 */
  updateDepsSkipped: (instance: string, notes: readonly string[]) => ({ title: `「${instance}」有 ${notes.length} 个前置需要注意`, body: notes.join("；") }),
  /** 「全部更新」重试时，上一次已经全部换好（或玩家另行更新、移除了），这一次没有要换的。 */
  modsAlreadyLatest: (instance: string) => ({ title: ALL_MODS_LATEST, body: `「${instance}」` }),
  resourcePack: (name: string) => ({ title: `已安装资源包 ${name}`, body: "请进入游戏后在「选项 → 资源包」中启用" }),
  shader: (name: string, instance: string) => ({ title: `已安装光影 ${name}`, body: `已设为「${instance}」的当前光影` }),
  datapack: (name: string, world: string | null) => ({
    title: `已安装数据包 ${name}`,
    body: world === null ? "此实例尚无存档。创建新世界时，请在「数据包」中选择此数据包" : `已放入存档「${world}」`,
  }),
  java: (major: number) => ({ title: `Java ${major} 已就绪`, body: "需要此 Java 的实例将自动使用" }),
  /** 下载完已固定给某个实例（崩溃诊断里的「下载 Java N」）。 */
  javaPinned: (major: number, instance: string) => ({ title: `Java ${major} 已就绪`, body: `「${instance}」将在下次启动时使用` }),
  /**
   * 要固定给它、或通知上要带启动的实例在发起下载时的游戏目录里，当前已换到别的目录：按实例名做会落到这边的同名实例上，
   * 所以没做。pinned 为 true 时是没固定上。
   */
  javaElsewhere: (major: number, instance: string, dir: string, pinned: boolean) => ({
    title: `Java ${major} 已就绪`,
    body: pinned ? `「${instance}」位于游戏目录 ${dir}，当前已切换到其他目录，未为该实例固定此 Java。请切换回该目录后在实例设置中选择 Java ${major}` : `「${instance}」位于游戏目录 ${dir}，请切换回该目录后启动`,
  }),
  /** 从任务日志恢复后重试成功、已没有入队时上下文的任务。 */
  finished: (title: string) => ({ title: `已完成：${title}` }),
  failed: (title: string, reason: string) => ({ title: `下载失败：${title}`, body: reason }),
  /** 补全不止下载：还要解压、校验、跑安装器，标题不说下载。 */
  repairFailed: (title: string, reason: string) => ({ title: `${title}失败`, body: reason }),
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
  moveFollowUps: (instance: string, items: readonly MoveFollowUpDto[]) => ({
    title: `「${instance}」已移动，有 ${items.length} 项需要注意`,
    body: items.map((item) => moveFollowUpText(item, instance)).join("；"),
  }),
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
  /** to 是升级后的版本（含加载器）；更新失败的 Mod 都已停用，升级前启用着的那些同时计在 disabled 里。 */
  upgraded: (instance: string, to: string, migrated: number, disabled: number, failed: number) => ({
    title: `「${instance}」已升级到 ${to}`,
    body: upgradedModsLine(migrated, disabled, failed),
  }),
  reverted: (instance: string) => ({
    title: `已回滚「${instance}」的升级`,
    body: "游戏版本、加载器与 Mod 已恢复到升级前。存档未改动，如需恢复，请在存档备份中选择升级前的备份。",
  }),
  switchAction: "切换过去",
  failedMany: (count: number, reasons: readonly string[]) => ({
    title: `${count} 个下载失败`,
    body: new Set(reasons).size === 1 ? reasons[0] : "原因各不相同",
  }),
  cancelled: (title: string) => ({ title: `已取消：${title}` }),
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
  worldRestored: (world: string, previousInRecycleBin: boolean) =>
    previousInRecycleBin ? { title: `已恢复「${world}」`, body: "原存档已移至回收站" } : { title: `已恢复「${world}」` },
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
  launchAction: "启动",
  /** 在资源管理器里选中刚生成的文件。 */
  revealAction: "打开所在文件夹",
  retryAction: "重试",
  viewAction: "查看",
} as const;
