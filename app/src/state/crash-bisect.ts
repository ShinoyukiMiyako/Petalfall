// 崩溃排查的前端状态。整台机器同一时间只有一次排查，崩溃页的卡片、渲染进程重载后的页面看的都是这一份：
// 第一次被用到时订阅排查事件，再问一次后端有没有进行中的排查（先订阅再查询，两者之间推出的进度不会漏）。
// 进行中的排查以后端推来的快照为准，每条进度带整份快照，直接替换；结局按游戏目录与实例记下（不同游戏目录里可以有
// 同名实例），玩家丢弃、重新开始或实例被删除、改名、移走之前一直在。
// 命令本身的失败（排查独占、游戏占用、实例锁、某一轮起不来）记成这个实例的失败结局，由卡片写出原文并给重试；
// 前端自己的缺陷（DTO 枚举不认得）直接抛出。

import { useSyncExternalStore } from "react";
import { isCrashCategory } from "../copy/flows";
import { gameDirKey, sameGameDir } from "../domain/paths";
import {
  crashBisectStatus,
  onCrashBisect,
  startCrashBisect,
  type BisectTrialDto,
  type CrashBisectEventDto,
  type CrashBisectReportDto,
  type CrashBisectSnapshotDto,
} from "../ipc/crash-bisect";
import type { UnlistenFn } from "../ipc/bridge";
import { IpcError, isCancelled } from "../ipc/errors";
import { cancelTask } from "../ipc/tasks";

export type { BisectConclusionDto, BisectTrialDto, BisectTrialKind, BisectVerdict, CrashBisectReportDto, CrashBisectSnapshotDto } from "../ipc/crash-bisect";

/** 命令失败时的错误，与 CommandError 同形。 */
export interface BisectFailure {
  code: string;
  message: string;
  detail?: unknown;
}

export type BisectOutcome = { kind: "finished"; report: CrashBisectReportDto } | { kind: "failed"; error: BisectFailure };

export interface ActiveBisect {
  taskId: string;
  /** 排查所在的游戏目录。 */
  gameDir: string;
  versionId: string;
  /** 最近一份快照；刚发出开始、后端还没推第一条进度时为 null。 */
  snapshot: CrashBisectSnapshotDto | null;
  /** 已请求停止：后端正在结束试跑中的游戏、删除副本。 */
  stopping: boolean;
}

export interface CrashBisectState {
  /** 已问过后端有没有进行中的排查。之前不知道别处是否在排查，不能开始。 */
  ready: boolean;
  active: ActiveBisect | null;
  /** 各实例最近一次排查的结局：外层按游戏目录（gameDirKey），里层按实例 id。取用经 bisectOutcomeOf。 */
  outcomes: ReadonlyMap<string, ReadonlyMap<string, BisectOutcome>>;
}

const INITIAL: CrashBisectState = { ready: false, active: null, outcomes: new Map() };

const TRIAL_KINDS: ReadonlySet<string> = new Set(["baseline", "no_mods", "search", "verify"]);
const VERDICTS: ReadonlySet<string> = new Set(["reproduced", "passed", "other_failure"]);
const PHASES: ReadonlySet<string> = new Set(["copying", "trial", "cleaning"]);
const CONCLUSIONS: ReadonlySet<string> = new Set(["not_reproduced", "not_mod_related", "found", "narrowed", "window_closed"]);

let state: CrashBisectState = INITIAL;
const listeners = new Set<() => void>();
/** 订阅与首次查询；dispose 之后为 null，下一次被用到时重来。 */
let initializing: Promise<void> | null = null;
let unlisten: UnlistenFn | null = null;
/** dispose 一次加一：之前发出的请求晚到的结果不再落进新的状态。 */
let generation = 0;
/** 任务 id 的序号，同一毫秒里连开两次也不重复。 */
let seq = 0;

function setState(next: CrashBisectState): void {
  state = next;
  for (const listener of [...listeners]) listener();
}

export function getCrashBisectState(): CrashBisectState {
  return state;
}

/** 这个游戏目录里这个实例最近一次排查的结局；没有为 undefined。 */
export function bisectOutcomeOf(of: CrashBisectState, gameDir: string, versionId: string): BisectOutcome | undefined {
  return of.outcomes.get(gameDirKey(gameDir))?.get(versionId);
}

/** 进行中的排查是不是这个游戏目录里的这个实例。 */
export function isBisecting(active: ActiveBisect, gameDir: string, versionId: string): boolean {
  return active.versionId === versionId && sameGameDir(active.gameDir, gameDir);
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  void ensureInitialized();
  return () => listeners.delete(listener);
}

function shapeError(what: string, dto: unknown): Error {
  return new Error(`崩溃排查的${what}形状不对：${JSON.stringify(dto)}`);
}

function checkTrial(dto: BisectTrialDto): BisectTrialDto {
  if (!TRIAL_KINDS.has(dto.kind) || !VERDICTS.has(dto.verdict) || !dto.categories.every(isCrashCategory)) throw shapeError("试跑记录", dto);
  return dto;
}

function checkSnapshot(dto: CrashBisectSnapshotDto): CrashBisectSnapshotDto {
  if (!PHASES.has(dto.phase) || (dto.current !== null && !TRIAL_KINDS.has(dto.current.kind))) throw shapeError("进度快照", dto);
  dto.trials.forEach(checkTrial);
  return dto;
}

function checkReport(dto: CrashBisectReportDto): CrashBisectReportDto {
  if (!CONCLUSIONS.has(dto.conclusion.kind)) throw shapeError("报告", dto);
  dto.trials.forEach(checkTrial);
  return dto;
}

function withOutcome(gameDir: string, versionId: string, outcome: BisectOutcome | null): CrashBisectState["outcomes"] {
  const dir = gameDirKey(gameDir);
  const inDir = new Map(state.outcomes.get(dir));
  if (outcome === null) inDir.delete(versionId);
  else inDir.set(versionId, outcome);
  const next = new Map(state.outcomes);
  if (inDir.size === 0) next.delete(dir);
  else next.set(dir, inDir);
  return next;
}

/** 这一次排查结束了：只在进行中的还是它时清掉，别的排查推来的结局不碰它。 */
function activeAfter(taskId: string): ActiveBisect | null {
  return state.active !== null && state.active.taskId === taskId ? null : state.active;
}

/** 换上后端的快照。停止请求发出之后快照照样在推，停止中的标记留着。 */
function adopt(snapshot: CrashBisectSnapshotDto): void {
  const prev = state.active;
  const stopping = prev !== null && prev.taskId === snapshot.task_id && prev.stopping;
  setState({
    ...state,
    active: { taskId: snapshot.task_id, gameDir: snapshot.game_dir, versionId: snapshot.version_id, snapshot, stopping },
    outcomes: withOutcome(snapshot.game_dir, snapshot.version_id, null),
  });
}

function settleFinished(taskId: string, report: CrashBisectReportDto): void {
  setState({ ...state, active: activeAfter(taskId), outcomes: withOutcome(report.game_dir, report.version_id, { kind: "finished", report }) });
}

function settleFailed(taskId: string, gameDir: string, versionId: string, error: BisectFailure): void {
  setState({ ...state, active: activeAfter(taskId), outcomes: withOutcome(gameDir, versionId, { kind: "failed", error }) });
}

function settleCancelled(taskId: string): void {
  setState({ ...state, active: activeAfter(taskId) });
}

function handleEvent(event: CrashBisectEventDto): void {
  switch (event.state) {
    case "running":
      adopt(checkSnapshot(event.snapshot));
      return;
    case "finished":
      settleFinished(event.task_id, checkReport(event.report));
      return;
    case "failed":
      settleFailed(event.task_id, event.game_dir, event.version_id, event.error);
      return;
    case "cancelled":
      settleCancelled(event.task_id);
      return;
    default:
      throw shapeError("事件", event);
  }
}

function ensureInitialized(): Promise<void> {
  if (initializing === null) {
    const gen = generation;
    initializing = (async () => {
      const stop = await onCrashBisect((event) => {
        if (gen === generation) handleEvent(event);
      });
      if (gen !== generation) {
        stop();
        return;
      }
      unlisten = stop;
      const snapshot = await crashBisectStatus();
      if (gen !== generation) return;
      // 查询期间事件已经推来了更新的快照或结局时，以事件为准
      if (snapshot !== null && state.active === null && bisectOutcomeOf(state, snapshot.game_dir, snapshot.version_id) === undefined) adopt(checkSnapshot(snapshot));
      setState({ ...state, ready: true });
    })();
  }
  return initializing;
}

/**
 * 开始排查当前游戏目录（gameDir）里的这个实例，排查结束（得出结论、失败或被停止）时兑现。结论与命令失败都记进状态、
 * 不抛出；只有前端自身的缺陷才 reject，交给外层统一错误处理。已有排查在进行或还没问过后端时调用是调用方的缺陷。
 */
export async function startBisect(gameDir: string, versionId: string): Promise<void> {
  if (!state.ready) throw new Error("尚未查询进行中的崩溃排查，不能开始");
  if (state.active !== null) throw new Error(`实例 ${state.active.versionId} 正在排查崩溃，不能再开始一次`);
  seq += 1;
  const taskId = `bisect-${Date.now().toString(36)}-${seq}`;
  const gen = generation;
  setState({ ...state, active: { taskId, gameDir, versionId, snapshot: null, stopping: false }, outcomes: withOutcome(gameDir, versionId, null) });
  let report: CrashBisectReportDto;
  try {
    report = await startCrashBisect(taskId, versionId);
  } catch (error) {
    if (gen !== generation) return;
    if (isCancelled(error)) {
      settleCancelled(taskId);
      return;
    }
    if (!(error instanceof IpcError)) throw error;
    settleFailed(taskId, gameDir, versionId, error.detail === undefined ? { code: error.code, message: error.message } : { code: error.code, message: error.message, detail: error.detail });
    return;
  }
  if (gen === generation) settleFinished(taskId, checkReport(report));
}

/** 请求停止进行中的排查；后端结束试跑中的游戏、删除副本后推 cancelled。还没收到第一份快照时后端尚未登记任务，不能停。 */
export async function stopBisect(): Promise<void> {
  const active = state.active;
  if (active === null || active.snapshot === null) throw new Error("没有可停止的崩溃排查");
  if (active.stopping) return;
  setState({ ...state, active: { ...active, stopping: true } });
  await cancelTask(active.taskId);
}

/** 丢弃这个游戏目录里这个实例的结局，卡片回到开始前的样子。 */
export function dismissBisectOutcome(gameDir: string, versionId: string): void {
  if (bisectOutcomeOf(state, gameDir, versionId) === undefined) return;
  setState({ ...state, outcomes: withOutcome(gameDir, versionId, null) });
}

/**
 * 实例被删除、改名或移出了游戏目录：丢掉它的结局，之后在这个目录里再建同名实例时不会挂上旧结论。gameDir 为 null
 * （还没读到当前目录）时各目录里这个 id 的结局都丢掉：宁可多丢一份，也不把旧结论留给新实例。
 */
export function forgetBisectOutcome(gameDir: string | null, versionId: string): void {
  if (gameDir !== null) {
    dismissBisectOutcome(gameDir, versionId);
    return;
  }
  if (![...state.outcomes.values()].some((inDir) => inDir.has(versionId))) return;
  const next = new Map<string, ReadonlyMap<string, BisectOutcome>>();
  for (const [dir, inDir] of state.outcomes) {
    const kept = new Map(inDir);
    kept.delete(versionId);
    if (kept.size > 0) next.set(dir, kept);
  }
  setState({ ...state, outcomes: next });
}

/** 退订并清空状态，下一次被用到时重新订阅、重新查询。之前发出的请求晚到的结果一律不再落进来。 */
export function disposeCrashBisect(): void {
  generation += 1;
  if (unlisten !== null) unlisten();
  unlisten = null;
  initializing = null;
  setState(INITIAL);
}

export function useCrashBisect(): CrashBisectState {
  return useSyncExternalStore(subscribe, getCrashBisectState, getCrashBisectState);
}
