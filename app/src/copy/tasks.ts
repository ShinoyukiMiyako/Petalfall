// 下载任务的文案：状态与类别、任务行标题与详情、分步名、拦截与失败原因、任务通知。按界面语言选表；按错误码、种类与状态
// 挑句子的逻辑只写这一份，句子在 tasks.zh-CN.ts 与两份译表里。

import { formatBytes } from "../domain/format";
import type { TaskError, TaskKind, TaskPhase, TaskStatus } from "../domain/types";
import type { CloneBlockerDto, UpgradeBlockerDto } from "../ipc/clone-upgrade";
import type { ResourceInstallOutcomeDto } from "../ipc/discover";
import type { BaseConflictDto, MoveBlockerDto, MoveFollowUpDto } from "../ipc/instances";
import { PACK_SIGNED_ERROR } from "../ipc/pack-signed";
import { selectCopy } from "../lib/i18n";
import { LOADER_LIBRARY_MISSING_REASON } from "./common";
import { DATA_FORMAT_TASK_FAILURE, moveTargetDataFormatUnreadableReason, moveTargetDataTooNewReason } from "./data-format";
import * as enUS from "./tasks.en-US";
import * as zhCN from "./tasks.zh-CN";
import * as zhTW from "./tasks.zh-TW";

export { versionWithLoader } from "./loader-version";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { TASK_STATUS_LABEL, TASK_KIND_LABEL, FOREIGN_TASK_TEXT, INSTALL_PHASE_LABEL, RETRY_GAME_DIR_REASON, RETRY_REPEATS_REASON, NEXT_LAUNCH_SUFFIX, ALL_MODS_LATEST } = copy;

/** 一个任务此刻的状态标签：显示任务状态的地方都用它，不直接取 TASK_STATUS_LABEL。 */
export function taskStatusLabel(task: { kind: TaskKind; status: TaskStatus }): string {
  const local = task.status === "running" ? copy.LOCAL_RUNNING_LABEL[task.kind] : undefined;
  return local === undefined ? TASK_STATUS_LABEL[task.status] : local;
}

/** 各语言表的任务详情里包住实例名的引号：简体与繁体是直角引号，英文是弯引号。 */
const MENTION_QUOTES = [
  ["「", "」"],
  ["“", "”"],
] as const;

export const TASK_TEXT = {
  ...copy.TASK_TEXT,
  /**
   * 实例改名后的详情：只换句子里的实例名。详情是写进任务日志的整句文案，版本号与前置数没有全都留在命令参数里，
   * 重启恢复的任务也没有入队上下文，所以不能按新名字重新生成。换过界面语言之后，日志里会有别的语言写下的详情，
   * 所以几种引号都认，换上名字后引号保持原样。
   */
  renamedDetail: (detail: string, from: string, to: string) => MENTION_QUOTES.reduce((text, [open, close]) => text.split(`${open}${from}${close}`).join(`${open}${to}${close}`), detail),
} as const;

/** 分步任务当前在第几步。long 用在横幅这类整句处，short 用在胶囊、任务行这类窄处。 */
export function taskPhaseText(phase: Pick<TaskPhase, "plan" | "index">, form: "long" | "short"): string {
  const key = phase.plan[phase.index];
  if (key === undefined) throw new Error(`步骤下标 ${phase.index} 超出步骤表 ${phase.plan.join()}`);
  return copy.PHASE_LINE[form](phase.index + 1, phase.plan.length, INSTALL_PHASE_LABEL[key]);
}

/** 前端给「上次关闭时中断」的任务用的错误码。 */
export const TASK_INTERRUPTED_CODE = "interrupted";

/**
 * 前端给「上次关闭时中断」的移动任务用的错误码。移动的结局由后端在下次打开时按移动日志收尾（做完或退回原处），
 * 前端不重放它，所以与能重试的 TASK_INTERRUPTED_CODE 分开。
 */
export const MOVE_INTERRUPTED_CODE = "move_interrupted";

/** 移动完成后要提示的一项，reason 是后端原文。 */
function moveFollowUpText(item: MoveFollowUpDto, instance: string): string {
  const text = copy.MOVE_FOLLOW_UP;
  switch (item.kind) {
    case "play_records":
      return text.play_records(item.reason);
    case "world_backups":
      return text.world_backups(item.reason);
    // 记录里还留着这个名字时，实例目录里没有 Mod、存档这些痕迹的实例会被那边的实例库当成依赖版本不列；后端下次打开时
    // 按移动日志再去掉，玩家不用做什么，只是切过去一时找不到它
    case "base_record":
      return text.base_record(instance, item.reason);
    case "cleanup":
      return text.cleanup(item.path, item.reason);
    // 实例已经在目标里，没存上的只是配置；下次打开时后端按移动日志补上，玩家不用做什么
    case "config":
      return text.config(item.reason);
  }
}

/** 连写实例名时最多写出来的个数，再多的只写总数。 */
const NAMED_LIMIT = 2;
/** 列出链接路径时最多写出来的条数。 */
const LINKS_LIMIT = 3;

/**
 * 目标里挡着一个基底版本的同名目录：哪个文件夹、为什么挡，以及玩家能怎么处理。有实例靠它运行时动不得它；实例库列着的
 * 切过去在界面里处理；不列的是早先落下、没人用的依赖版本，界面里找不到，只能到文件夹里处理。不替玩家删。
 */
function baseConflictText(conflict: BaseConflictDto): string {
  const text = copy.BASE_CONFLICT;
  const blocked = text.blocked(conflict.path, conflict.id, conflict.reason);
  if (conflict.dependents.length > 0) return text.hasDependents(blocked, conflict.dependents.slice(0, NAMED_LIMIT), conflict.dependents.length);
  return conflict.listed ? text.listed(blocked) : text.unused(blocked);
}

/** 拦着一次移动的原因：预检弹窗逐条列出，执行时被拦下的失败原因也用它。 */
export function moveBlockerReason(blocker: MoveBlockerDto): string {
  const text = copy.MOVE_BLOCKER;
  switch (blocker.kind) {
    case "same_directory":
      return text.same_directory;
    case "target_inside_source":
      return text.target_inside_source;
    case "name_taken":
      return text.name_taken;
    case "has_dependents":
      return text.has_dependents(blocker.dependents.slice(0, NAMED_LIMIT), blocker.dependents.length);
    case "links":
      return text.links(blocker.paths.slice(0, LINKS_LIMIT), blocker.paths.length);
    // 较早的任务日志只记了基底的 id
    case "base_conflict":
      return blocker.conflicts === undefined ? text.base_conflict(blocker.bases) : copy.BASE_CONFLICT.all(blocker.conflicts.map(baseConflictText));
    case "insufficient_space":
      return text.insufficient_space(formatBytes(blocker.needed), formatBytes(blocker.available));
    case "pending":
      return text.pending;
    // 只在执行时出现：任务带着发起时的游戏目录，切换之后重试会被后端拦下，不去动新目录里同名的实例
    case "source_changed":
      return text.source_changed;
    case "data_too_new":
      return moveTargetDataTooNewReason(blocker);
    case "data_format_unreadable":
      return moveTargetDataFormatUnreadableReason(blocker.reason);
  }
}

/** 拦着一次复制的原因：复制弹窗逐条列出，主按钮的禁用原因取第一条。 */
export function cloneBlockerReason(blocker: CloneBlockerDto): string {
  const text = copy.CLONE_BLOCKER;
  switch (blocker.kind) {
    case "not_ready":
      return text.not_ready(blocker.reason);
    case "links":
      return text.links;
    case "insufficient_space":
      return text.insufficient_space(formatBytes(blocker.needed), formatBytes(blocker.available));
  }
}

/** 拦着一次升级的原因：升级弹窗逐条列出，主按钮的禁用原因取第一条。 */
export function upgradeBlockerReason(blocker: UpgradeBlockerDto): string {
  const text = copy.UPGRADE_BLOCKER;
  switch (blocker.kind) {
    case "not_ready":
      return text.not_ready(blocker.reason);
    case "not_isolated":
      return text.not_isolated;
    case "has_dependents":
      return text.has_dependents(blocker.dependents);
    case "external_loader":
      return text.external_loader(blocker.name);
    case "current_unknown":
      return text.current_unknown(blocker.reason);
    case "same_as_current":
      return text.same_as_current;
  }
}

/** 在原版实例上安装加载器被拦下的原因：底下是同一份升级预检，说到升级的几条换成安装加载器的说法。 */
export function addLoaderBlockerReason(blocker: UpgradeBlockerDto): string {
  const text = copy.ADD_LOADER_BLOCKER;
  switch (blocker.kind) {
    case "not_isolated":
      return text.not_isolated;
    case "has_dependents":
      return text.has_dependents(blocker.dependents);
    case "external_loader":
      return text.external_loader(blocker.name);
    case "not_ready":
    case "current_unknown":
    case "same_as_current":
      return upgradeBlockerReason(blocker);
  }
}

/**
 * 任务失败原因（行内与 Toast 正文）。能归类的给统一说法，其余用记录里的 message：简体中文界面是后端原文，其他语言是
 * 记录失败时按错误码与结构化细节写好的一句（state/errors 的 errorRecord）。任务日志不存结构化细节，到这里再译就说不出
 * 是哪个文件、哪个地址了。
 */
export function taskFailureReason(error: TaskError): string {
  const text = copy.FAILURE_REASON;
  switch (error.code) {
    case TASK_INTERRUPTED_CODE:
      return text.interrupted;
    case MOVE_INTERRUPTED_CODE:
      return text.moveInterrupted;
    // 较早的任务日志没有 move_blocker，照后端原文给出
    case "instance_move_blocked":
      return error.move_blocker === undefined ? error.message : moveBlockerReason(error.move_blocker);
    case "instance_move_verify_failed":
      return text.moveVerifyFailed;
    // 后端的消息里已是拦着它的那一项的完整说法，任务日志不另存拦截项
    case "instance_clone_blocked":
    case "instance_upgrade_blocked":
    case "upgrade_not_revertible":
      return error.message;
    // 前端重试前已经比对过，后端还是拦下：切换目录与重试撞在了一起
    case "game_dir_changed":
      return text.gameDirChanged;
    case "network_failed":
      return text.networkFailed;
    case "hash_mismatch":
      return text.hashMismatch;
    case "install_unsafe_path":
      return text.unsafePath;
    // 主项或前置有一个不是 .jar 就整份不装，是哪个文件在后端原文里
    case "mod_file_unsupported":
      return text.modFileUnsupported;
    case "loader_library_missing":
      return LOADER_LIBRARY_MISSING_REASON;
    case "curseforge_key_rejected":
      return text.curseforgeKeyRejected;
    case "curseforge_key_missing":
      return text.curseforgeKeyMissing;
    case "distribution_blocked":
      // 较早的任务日志只存了错误码与原文（原文里列着文件名），没有清单时照原文给出
      return error.blocked_files === undefined ? error.message : text.blockedFiles(error.blocked_files.length);
    case "modpack_unsupported_compression":
      return text.unsupportedCompression;
    case "world_in_use":
      return text.worldInUse;
    case "world_backup_corrupt":
      return text.worldBackupCorrupt;
    case "world_backup_not_found":
      return text.worldBackupNotFound;
    // 原存档已进回收站、恢复出的副本留在临时目录：两个位置都在后端原文里，统一说法会把它们丢掉
    case "world_restore_incomplete":
      return error.message;
    case "modpack_export_check_failed":
      return text.exportCheckFailed;
    case "game_dir_data_too_new":
    case "data_format_unreadable":
      return DATA_FORMAT_TASK_FAILURE[error.code];
    case PACK_SIGNED_ERROR.linkInvalid:
      return text.signed.linkInvalid;
    case PACK_SIGNED_ERROR.manifestUnreachable:
      return text.signed.manifestUnreachable;
    case PACK_SIGNED_ERROR.manifestInvalid:
      return text.signed.manifestInvalid;
    case PACK_SIGNED_ERROR.needsNewerLauncher:
      return text.signed.needsNewerLauncher;
    case PACK_SIGNED_ERROR.signatureInvalid:
      return text.signed.signatureInvalid;
    case PACK_SIGNED_ERROR.unknownSigner:
      return text.signed.unknownSigner;
    case PACK_SIGNED_ERROR.signerRevoked:
      return text.signed.signerRevoked;
    case PACK_SIGNED_ERROR.previewStale:
      return text.signed.previewStale;
    case PACK_SIGNED_ERROR.hostRefused:
      return text.signed.hostRefused;
    case PACK_SIGNED_ERROR.notSubscribed:
      return text.signed.notSubscribed;
    case PACK_SIGNED_ERROR.passphraseWrong:
      return text.signed.passphraseWrong;
    case PACK_SIGNED_ERROR.backupRequired:
      return text.signed.backupRequired;
    case PACK_SIGNED_ERROR.backupInvalid:
      return text.signed.backupInvalid;
    case PACK_SIGNED_ERROR.keyMismatch:
      return text.signed.keyMismatch;
    case PACK_SIGNED_ERROR.publisherExists:
      return text.signed.publisherExists;
    case PACK_SIGNED_ERROR.keyFailed:
      return text.signed.keyFailed;
    case PACK_SIGNED_ERROR.signerCorrupt:
      return text.signed.signerCorrupt;
    case PACK_SIGNED_ERROR.destinationNotEmpty:
      return text.signed.destinationNotEmpty;
    default:
      return error.message;
  }
}

/** 落地时目录已换的通知正文。missed 是因此没做的事，没有为 null。 */
function landedElsewhere(dir: string, missed: string | null): string {
  return missed === null ? copy.LANDED_ELSEWHERE.body(dir) : copy.LANDED_ELSEWHERE.withMissed(dir, missed);
}

/** 新建、导入落地时目录已换：没写上的封面与侧栏固定。 */
function unsettled(cover: boolean, pin: boolean): string | null {
  if (cover && pin) return copy.LANDED_ELSEWHERE.coverAndPin;
  if (cover) return copy.LANDED_ELSEWHERE.cover;
  return pin ? copy.LANDED_ELSEWHERE.pin : null;
}

/**
 * 升级完成通知的正文：按数量拼出更新、停用与更新失败的 Mod 数，第一项带上「Mod」，都为 0 时说无需改动。
 * 更新失败的不写成停用数的一部分：升级前就停用着的更新失败时不计入 disabled。
 */
function upgradedModsLine(migrated: number, disabled: number, failed: number): string {
  const text = copy.UPGRADED_MODS;
  const parts: string[] = [];
  if (migrated > 0) parts.push(text.migrated(migrated, true));
  if (disabled > 0) parts.push(text.disabled(disabled, parts.length === 0));
  if (failed > 0) parts.push(text.failed(failed, parts.length === 0));
  return parts.length === 0 ? text.none : text.all(parts);
}

const toast = copy.TASK_TOAST;

type PackLanding = Pick<ResourceInstallOutcomeDto, "replaced" | "active">;

/** 装资源包、光影、数据包的通知：换下了旧文件才说「已更新」，并交代旧文件的去向。 */
function packToast(name: string, landing: PackLanding, state: string, installed: typeof toast.shader, updated: typeof toast.shader) {
  return landing.replaced.length === 0 ? installed(name, state) : updated(name, copy.PACK_LANDED.withReplaced(state));
}

export const TASK_TOAST = {
  ...toast,
  resourcePack: (name: string, landing: PackLanding) =>
    packToast(name, landing, landing.active === true ? copy.PACK_LANDED.resourcePackActive : copy.PACK_LANDED.resourcePackIdle, toast.resourcePack, toast.resourcePackUpdated),
  shader: (name: string, instance: string, landing: PackLanding) =>
    packToast(name, landing, (landing.active === true ? copy.PACK_LANDED.shaderActive : copy.PACK_LANDED.shaderIdle)(instance), toast.shader, toast.shaderUpdated),
  datapack: (name: string, world: string | null, landing: PackLanding) =>
    packToast(name, landing, world === null ? copy.PACK_LANDED.datapackNoWorld : copy.PACK_LANDED.datapack(world), toast.datapack, toast.datapackUpdated),
  readyElsewhere: (name: string, dir: string, cover: boolean, pin: boolean) => toast.readyElsewhere(name, landedElsewhere(dir, unsettled(cover, pin))),
  importedElsewhere: (name: string, dir: string, cover: boolean, pin: boolean) => toast.importedElsewhere(name, landedElsewhere(dir, unsettled(cover, pin))),
  repairedElsewhere: (name: string, dir: string, reinstalledLoader: boolean, launchAfter: boolean) => ({
    title: (reinstalledLoader ? toast.loaderReinstalled(name) : toast.repaired(name)).title,
    body: landedElsewhere(dir, launchAfter ? copy.LANDED_ELSEWHERE.launch : null),
  }),
  /**
   * 要固定给它、或通知上要带启动的实例在发起下载时的游戏目录里，当前已换到别的目录：按实例名做会落到这边的同名实例上，
   * 所以没做。pinned 为 true 时是没固定上。
   */
  javaElsewhere: (major: number, instance: string, dir: string, pinned: boolean) => (pinned ? toast.javaNotPinned(major, instance, dir) : toast.javaElsewhere(major, instance, dir)),
  /** 移动已经完成、有几项没跟过去：完成通知之后补一条，正文逐项写原因。 */
  moveFollowUps: (instance: string, items: readonly MoveFollowUpDto[]) => toast.moveFollowUps(instance, items.map((item) => moveFollowUpText(item, instance))),
  /** to 是升级后的版本（含加载器）；更新失败的 Mod 都已停用，升级前启用着的那些同时计在 disabled 里。 */
  upgraded: (instance: string, to: string, migrated: number, disabled: number, failed: number) => toast.upgraded(instance, to, upgradedModsLine(migrated, disabled, failed)),
  failedMany: (count: number, reasons: readonly string[]) => toast.failedMany(count, new Set(reasons).size === 1 ? reasons[0] : copy.MIXED_REASONS),
} as const;
