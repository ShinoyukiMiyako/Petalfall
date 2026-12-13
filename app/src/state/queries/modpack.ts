// 整合包就地更新的按需查询：状态、版本表、更新计划、更新记录、可改用整合包版本的配置，以及回到上一版的预览。
// key 以「<前缀>:<实例 id>」命名，整合包任务结束、改动 Mod 后按前缀失效（见 store）。页面从这里引入整合包更新的类型，不直接引 ipc/。
// 新版本检查沿用 queries/modpack-follow 的 useModpackUpdate（与头图同一个 key）。

import { useEffect, useRef } from "react";
import { listModpackVersions, modpackAdoptableFiles, modpackUpdateHistory, planModpackUpdate } from "../../ipc/modpack-sync";
import type { ModpackHistoryEntryDto, ModpackPlanDto, ModpackSyncStatusDto, ModpackVersionDto, PackVersionRefDto, PlanChoicesDto } from "../../ipc/modpack-sync";
import { cancelTask } from "../../ipc/tasks";
import { invalidate, useResource, type ResourceResult } from "../resource";
import { modpackUpdateKey } from "./modpack-follow";

export {
  CONFIRM_REASON_KINDS,
  DELIST_KINDS,
  FILE_PROVENANCES,
  FOLLOW_LEVELS,
  GATE_RULES,
  HISTORY_KINDS,
  LEDGER_ORIGINS,
  LINE_CHANGES,
  MODPACK_SYNC_ERROR,
  PAUSE_REASONS,
  PENDING_KINDS,
} from "../../ipc/modpack-sync";
export type {
  BackfillDto,
  BackupClear,
  ConfirmReasonDto,
  DelistSignalDto,
  FileProvenance,
  FinishMode,
  FollowLevel,
  GateRule,
  HistoryKind,
  HistoryModDto,
  ManagedModDto,
  ModpackBackupUsageDto,
  ModpackHistoryEntryDto,
  ModpackPlanDto,
  ModpackSyncOutcomeDto,
  ModpackSyncStatusDto,
  ModpackVersionDto,
  PackBackupDto,
  PackLineDto,
  PackVersionRefDto,
  PauseReason,
  PendingApplyDto,
  PlanChoicesDto,
  PlanCountsDto,
  PlanLineDto,
  PlanModDto,
  RollbackTargetDto,
  SettableFollowLevel,
} from "../../ipc/modpack-sync";
export { MODPACK_SYNC_STATUS_RESOURCE, modpackSyncStatusKey, useModpackSyncStatus, useModpackUpdate } from "./modpack-follow";

/** modpack-versions:<id> —— 平台上的版本表。按需订阅：打开版本下拉或点「检查更新」时才给 id。 */
export const MODPACK_VERSIONS_RESOURCE = "modpack-versions";
/** modpack-plan:<id>:<版本 id>:<选择> —— 更新计划。每次挂上都先丢掉旧结果再取，读到的是这一刻的盘面。 */
export const MODPACK_PLAN_RESOURCE = "modpack-plan";
/** modpack-history:<id> —— 更新记录，新的在前。 */
export const MODPACK_HISTORY_RESOURCE = "modpack-history";
/** modpack-adoptable:<id> —— 此刻可以改用整合包版本的配置。读的是盘面，每次订阅上都先丢掉旧结果再取。 */
export const MODPACK_ADOPTABLE_RESOURCE = "modpack-adoptable";

export function modpackVersionsKey(id: string): string {
  return `${MODPACK_VERSIONS_RESOURCE}:${id}`;
}

export function modpackHistoryKey(id: string): string {
  return `${MODPACK_HISTORY_RESOURCE}:${id}`;
}

function need(value: string | null, what: string): string {
  if (value === null) throw new Error(`未启用的整合包查询被调用：缺${what}`);
  return value;
}

export function useModpackVersions(id: string | null): ResourceResult<ModpackVersionDto[]> {
  return useResource(id === null ? null : modpackVersionsKey(id), () => listModpackVersions(need(id, "实例")));
}

/**
 * 「检查更新」：重取新版本检查与已订阅的版本表（没人订阅的版本表直接丢掉，下次打开下拉再取）。检查取完会失效整合包状态
 * （见 modpack-follow 的检查请求）。检查只在订阅着时重取：「不跟随」的实例由卡先以 requested 订阅上，再点才走到这里。
 */
export function recheckModpack(id: string): void {
  invalidate(modpackUpdateKey(id));
  invalidate(modpackVersionsKey(id));
}

let planSeq = 0;
/** 计划命令登记任务表只为能取消，前端不把它放进任务表；每次取用一个新 id。 */
function planTaskId(): string {
  planSeq += 1;
  return `modpack-plan-${Date.now().toString(36)}-${planSeq}`;
}

/** 选择里的三组路径各自排序后拼进 key：同一份选择不论勾选先后都落到同一个 key 上。 */
function choicesKey(choices: PlanChoicesDto): string {
  const part = (paths: readonly string[]) => JSON.stringify([...paths].sort());
  return `${part(choices.restore_missing)}${part(choices.keep_missing)}${part(choices.adopt_pack)}`;
}

/**
 * 更新计划。key 带上目标版本与选择；每次挂上（或 key 变了）先丢掉旧结果再订阅，与导出预览同一做法。计划命令占着实例的
 * 「改动中」：换了 key 或重取时上一次还在算就先取消它，卸载时还在算也取消，不让它多占几秒。id 或 versionId 为 null 时不请求。
 */
export function useModpackPlan(id: string | null, versionId: string | null, choices: PlanChoicesDto): ResourceResult<ModpackPlanDto> {
  const k = id === null || versionId === null ? null : `${MODPACK_PLAN_RESOURCE}:${id}:${versionId}:${choicesKey(choices)}`;
  // 在订阅之前同步丢弃：放进 effect 的话首帧就会先读到缓存里上一次打开时的结果
  const fresh = useRef<string | null>(null);
  if (k !== null && fresh.current !== k) {
    fresh.current = k;
    invalidate(k);
  }
  const running = useRef<string | null>(null);
  // 取消失败（命令本身出错）不在这里吞：交给未处理的拒绝报出来
  const cancelRunning = () => {
    const taskId = running.current;
    running.current = null;
    if (taskId !== null) void cancelTask(taskId);
  };
  const mounted = useRef(false);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
      // StrictMode 的二次执行先卸载再立即挂回：延后一个宏任务再看，挂回来了就不取消正在算的那次
      setTimeout(() => {
        if (!mounted.current) cancelRunning();
      }, 0);
    };
  }, []);
  return useResource(k, async () => {
    cancelRunning();
    const taskId = planTaskId();
    running.current = taskId;
    try {
      return await planModpackUpdate({ taskId, id: need(id, "实例"), versionId: need(versionId, "目标版本"), choices });
    } finally {
      if (running.current === taskId) running.current = null;
    }
  });
}

export function useModpackHistory(id: string | null): ResourceResult<ModpackHistoryEntryDto[]> {
  return useResource(id === null ? null : modpackHistoryKey(id), () => modpackUpdateHistory(need(id, "实例")));
}

const adoptableKey = (id: string) => `${MODPACK_ADOPTABLE_RESOURCE}:${id}`;

function readAdoptable(id: string | null): Promise<string[]> {
  if (id === null) throw new Error("未启用的整合包查询被调用：缺实例");
  return modpackAdoptableFiles(id);
}

/**
 * 可以改用整合包版本的配置（路径，已排好）。玩家随时会在游戏外改配置，没有别的时机让它失效：每次从不订阅变成订阅
 * （打开更新记录）都先丢掉缓存里的结果，读到的是这一刻的盘面。id 为 null 时不请求。
 */
export function useModpackAdoptable(id: string | null): ResourceResult<string[]> {
  const k = id === null ? null : adoptableKey(id);
  // 在订阅之前同步丢弃，理由同 useModpackPlan
  const fresh = useRef<string | null>(null);
  if (fresh.current !== k) {
    fresh.current = k;
    if (k !== null) invalidate(k);
  }
  return useResource(k, () => readAdoptable(id));
}

/**
 * 同一份清单，不先丢掉：改用确认从更新记录打开，用的是记录刚读到的那份。这里再丢掉的话，退场中的记录弹窗还订阅着，
 * 渲染途中的失效会去改它的状态。
 */
export function useModpackAdoptableAsRead(id: string | null): ResourceResult<string[]> {
  return useResource(id === null ? null : adoptableKey(id), () => readAdoptable(id));
}

/** 上一版在不在平台上：在、不在版本表里、取表失败无法确认、版本表还在读。 */
export type RollbackListing = "listed" | "unlisted" | "unknown" | "loading";

export interface RollbackPreview {
  /** 此刻的版本；导入时不知道为 null。 */
  from: PackVersionRefDto | null;
  /** 回到的那一版。 */
  to: PackVersionRefDto;
  /** 交回 rollback_modpack 的 backupId。 */
  backupId: string;
  listing: RollbackListing;
  /** 回去之后变旧的 Mod 数：取把这份备份留下的那条更新记录的 updated 条数；找不到那条记录为 null（不写这一句）。 */
  olderMods: number | null;
}

/**
 * 回到上一版的预览，不另设命令：来回两版与 backupId 取状态的 rollback_target，上一版在不在平台上看版本表，
 * 变旧的 Mod 数看更新记录。没有可回的上一版（rollback_target 为 null，例如刚清掉备份）时为 null。
 */
export function rollbackPreview(status: ModpackSyncStatusDto, versions: ResourceResult<ModpackVersionDto[]>, history: readonly ModpackHistoryEntryDto[]): RollbackPreview | null {
  const target = status.rollback_target;
  if (target === null) return null;
  const listing: RollbackListing =
    versions.status === "loading" ? "loading" : versions.status === "error" ? "unknown" : versions.data.some((v) => v.version.version_id === target.version.version_id) ? "listed" : "unlisted";
  const record = history.find((entry) => entry.kind === "update" && entry.backup_ids.includes(target.backup_id));
  return { from: status.current, to: target.version, backupId: target.backup_id, listing, olderMods: record === undefined ? null : record.updated.length };
}
