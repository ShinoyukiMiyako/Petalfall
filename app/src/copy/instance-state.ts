// 实例状态的文案：没装完、损坏、删除、补全不了时的出路，以及被占用时各操作的禁用原因。文字按界面语言取自 instance-state.<语言>.ts，
// 这里只放按状态与种类挑句子的逻辑。

import type { BaseBusyLock, InstanceLock } from "../domain/instance-locks";
import type { CurrentUnknownReasonDto } from "../ipc/clone-upgrade";
import type { BrokenReasonDto, FileFaultDetail, RepairRefusalDto, UnrepairableDto } from "../ipc/instances";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./instance-state.en-US";
import * as zhCN from "./instance-state.zh-CN";
import * as zhTW from "./instance-state.zh-TW";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { BASE_ACTIVITY_LABEL, INSTANCE_IN_USE_COPY, MODPACK_FALLBACK_NAME, MODPACK_REIMPORT_COPY, REPAIR_EXIT_COPY } = copy;

const { BASE_BUSY_COPY, BROKEN_COPY, CURRENT_UNKNOWN_COPY, DELETE_BLOCKED_COPY, INCOMPLETE_COPY, INSTANCE_LOCK_REASON, REPAIR_REFUSED_COPY, UNREPAIRABLE_COPY } = copy;

// ---------------------------------------------------------------- 实例未完成

type IncompleteInput = {
  kind: "install" | "repair" | "modpack" | "unknown";
  outcome: "pending" | "failed" | "cancelled" | "unknown";
  /** 标记里记下的错误，message 已按界面语言写好；标记本身读不出来时 code 为 marker_unreadable，带着是哪个文件与原因。 */
  error: { code: string; message: string; detail?: FileFaultDetail } | null;
};

/** 标记文件读不出来时后端放进 error 的码：标记里没有错误可说，说的是这份文件。 */
export const MARKER_UNREADABLE_CODE = "marker_unreadable";

/** 实例未完成标记对应的 brokenReason。 */
export function incompleteReason(incomplete: IncompleteInput): string {
  const { kind, outcome, error } = incomplete;
  if (error !== null && error.code === MARKER_UNREADABLE_CODE) {
    if (error.detail === undefined) throw new Error(`未完成标记读不出来，却没说是哪个文件：${error.message}`);
    return INCOMPLETE_COPY.markerUnreadable({ message: error.message, ...error.detail });
  }
  const message = error === null ? null : error.message;
  if (kind === "unknown" || outcome === "unknown") return INCOMPLETE_COPY.unknown(message);
  if (kind === "modpack") return INCOMPLETE_COPY.modpack;
  const lines = INCOMPLETE_COPY[kind];
  return outcome === "failed" ? lines.failed(message) : lines[outcome];
}

// ---------------------------------------------------------------- 实例损坏

/** 版本 JSON 为什么用不了。 */
export function brokenReasonText(reason: BrokenReasonDto): string {
  switch (reason.kind) {
    case "missing_json":
      return BROKEN_COPY.missingJson;
    case "parse":
      return BROKEN_COPY.parse(reason);
    case "unreadable":
      return BROKEN_COPY.unreadable(reason);
  }
}

/** 补全为什么修不好；broken 是同一个实例的版本 JSON 为什么用不了，只有 unknown_loader 与 modpack 的判定用不上它、可以为 null。 */
export function unrepairableReasonText(unrepairable: UnrepairableDto, broken: BrokenReasonDto | null): string {
  if (unrepairable.kind === "unknown_loader") return UNREPAIRABLE_COPY.unknownLoader[unrepairable.source](unrepairable.loader);
  if (unrepairable.kind === "modpack") return UNREPAIRABLE_COPY.modpack;
  if (broken === null) throw new Error(`补全修不好，却没说版本 JSON 为什么用不了：${unrepairable.kind}`);
  if (unrepairable.kind === "unreadable") return brokenReasonText(broken);
  // 读不出来的另有一类：文件可能完好，说不上有没有记录可照着重装
  if (broken.kind === "unreadable") throw new Error("版本 JSON 读不出来，却说没有安装记录可照着重装");
  const reason = broken.kind === "missing_json" ? UNREPAIRABLE_COPY.noRecord.missingJson : UNREPAIRABLE_COPY.noRecord.parse(broken);
  return unrepairable.rename_to === null ? reason : UNREPAIRABLE_COPY.withRename(reason, unrepairable.rename_to);
}

function repairRefusalText(refusal: RepairRefusalDto): string {
  switch (refusal.kind) {
    case "unrepairable":
      return unrepairableReasonText(refusal.unrepairable, refusal.broken_reason);
    case "external_loader":
      return REPAIR_REFUSED_COPY.externalLoader(refusal.loader);
    case "no_loader":
      return REPAIR_REFUSED_COPY.noLoader;
    case "loader_version":
      return REPAIR_REFUSED_COPY.loaderVersion(refusal.loader);
    case "game_version":
      return REPAIR_REFUSED_COPY.gameVersion;
  }
}

/** 补全或重新安装加载器被拒的整句。 */
export function repairRefusedText(id: string, refusal: RepairRefusalDto): string {
  return REPAIR_REFUSED_COPY.sentence(id, repairRefusalText(refusal));
}

/** 升级前读不出实例当前装的是什么。 */
export function currentUnknownText(reason: CurrentUnknownReasonDto): string {
  switch (reason.kind) {
    case "loader_version":
      return CURRENT_UNKNOWN_COPY.loaderVersion(reason.loader);
    case "game_version":
      return CURRENT_UNKNOWN_COPY.gameVersion;
    default:
      return brokenReasonText(reason);
  }
}

// ---------------------------------------------------------------- 删除实例

/** 依赖它的实例最多点名几个，其余写总数。 */
const NAMED_DEPENDENTS = 2;

/** 删除预览看出有实例经继承依赖它：这时删不了，确认框里经 blocked 说明。 */
function hasDependents(name: string, dependents: readonly string[]): { title: string; body: string } {
  if (dependents.length === 0) throw new Error(`没有实例依赖「${name}」，不该走到这句`);
  return { title: DELETE_BLOCKED_COPY.title(name), body: DELETE_BLOCKED_COPY.body(dependents.slice(0, NAMED_DEPENDENTS), dependents.length) };
}

/** 见 instance-state.zh-CN.ts 的同名表。 */
export const DELETE_INSTANCE_COPY = {
  ...copy.DELETE_INSTANCE_COPY,
  hasDependents,
  /** 删除预览看出有实例依赖它时确认框的正文：删不了，确认键一直不可按。 */
  blocked: (name: string, dependents: readonly string[]): string => {
    const { title, body } = hasDependents(name, dependents);
    return DELETE_BLOCKED_COPY.sentence(title, body);
  },
} as const;

// ---------------------------------------------------------------- 补全修不好时的出路

/** 版本 JSON 读不出来的实例接在原因后面的那句提示；pending：实例还带着未完成标记。 */
export function unreadableHint(pending: boolean): string {
  return pending ? REPAIR_EXIT_COPY.unreadablePendingHint : REPAIR_EXIT_COPY.unreadableHint;
}

/** 整合包的显示名：「RLCraft 2.9.3」；整合包没写版本时只写名字。实例库卡片、头图标签与实例信息共用。 */
export function modpackLabel(pack: { name: string; version: string | null }): string {
  return pack.version === null ? pack.name : `${pack.name} ${pack.version}`;
}

// ---------------------------------------------------------------- 实例锁

/**
 * 失败任务挂在移动中的实例上时重试的悬停原因，与移动菜单项同一句。不说「完成后才能重试」：移动成功后这些任务跟着实例
 * 记到了目标目录，要切过去才能重试。
 */
export const RETRY_MOVING_REASON = INSTANCE_LOCK_REASON.moving.move;

/**
 * 锁定原因的悬停文字；没有锁为 undefined，可以直接交给 disabledReason。
 * modpackUpdate 是整合包的就地更新、回滚与处理中断：它们连同依赖的版本一起占住、借安装中的占用，锁的矩阵与补全相同。
 * addLoader 是为原版实例安装加载器：底下就是升级任务，锁的矩阵与 upgrade 相同，只是原因要说按钮上的那个动作。
 */
export function lockReason(
  lock: InstanceLock | BaseBusyLock | null,
  kind: "mods" | "rename" | "repair" | "reinstallLoader" | "delete" | "move" | "modpackUpdate" | "clone" | "upgrade" | "addLoader",
): string | undefined {
  if (lock === null) return undefined;
  if (typeof lock === "object") {
    if (lock.kind === "base_busy") {
      if (kind !== "repair" && kind !== "reinstallLoader" && kind !== "move" && kind !== "modpackUpdate") throw new Error(`依赖的实例正忙只挡补全、移动与更新整合包，不会锁住 ${kind}`);
      return BASE_BUSY_COPY[kind](lock.base, BASE_ACTIVITY_LABEL[lock.activity]);
    }
    if (kind === "mods") throw new Error("被别的实例当作基底时照样能改动 Mod，不会因此锁住 Mod 操作");
    if (kind === "clone") throw new Error("复制只读实例目录，与被别的实例当作基底兼容，不会因此锁住复制");
    return INSTANCE_IN_USE_COPY[kind](lock.usedBy);
  }
  if (lock === "moving") return INSTANCE_LOCK_REASON.moving[kind];
  if (lock === "cloning") {
    if (kind === "clone") throw new Error("另一份复制在前端排队，正在复制不会锁住复制");
    return INSTANCE_LOCK_REASON.cloning[kind];
  }
  if (lock === "modifying" || lock === "backing_up") {
    if (kind === "mods") throw new Error(`${lock} 与改动 Mod 互相兼容，不会因此锁住 Mod 操作`);
    return lock === "modifying" ? INSTANCE_LOCK_REASON.modifying[kind] : INSTANCE_LOCK_REASON.backingUp[kind];
  }
  if (kind === "rename") return lock === "running" ? INSTANCE_LOCK_REASON.renameRunning : INSTANCE_LOCK_REASON.renameInstalling;
  if (kind === "move") return lock === "running" ? INSTANCE_LOCK_REASON.moveRunning : INSTANCE_LOCK_REASON.moveInstalling;
  if (kind === "clone") return lock === "running" ? INSTANCE_LOCK_REASON.cloneRunning : INSTANCE_LOCK_REASON.cloneInstalling;
  if (kind === "upgrade") return lock === "running" ? INSTANCE_LOCK_REASON.upgradeRunning : INSTANCE_LOCK_REASON.upgradeInstalling;
  if (kind === "addLoader") return lock === "running" ? INSTANCE_LOCK_REASON.addLoaderRunning : INSTANCE_LOCK_REASON.addLoaderInstalling;
  if (kind === "mods") return lock === "running" ? INSTANCE_LOCK_REASON.runningMods : INSTANCE_LOCK_REASON.installing;
  if ((kind === "repair" || kind === "reinstallLoader" || kind === "modpackUpdate") && lock === "installing") return INSTANCE_LOCK_REASON.repairInProgress;
  return INSTANCE_LOCK_REASON.running;
}
