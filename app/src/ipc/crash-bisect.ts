// 崩溃排查：在实例副本上分批停用 Mod、反复试跑，找出引起启动崩溃的最小一组 Mod。原实例不动；结论由界面交给玩家，
// 确认后经 set_mods_enabled 停用原实例里的文件。进度与结局经 CRASH_BISECT_EVENT 推送，每条进度带整份快照。

import { invoke, listen, type UnlistenFn } from "./bridge";
import type { CrashCategory } from "./diagnostics";

export const CRASH_BISECT_EVENT = "petalfall://crash-bisect";

/** baseline：全部候选启用，确认能复现并量出崩溃时刻；no_mods：全部停用；search：二分中的一轮；verify：停用建议的那组之后复跑。 */
export type BisectTrialKind = "baseline" | "no_mods" | "search" | "verify";

/** other_failure：崩了，但线索与基准对不上，多半是停用造成的连带，不算复现。 */
export type BisectVerdict = "reproduced" | "passed" | "other_failure";

export interface BisectTrialDto {
  /** 从 1 起。 */
  index: number;
  kind: BisectTrialKind;
  enabled_count: number;
  verdict: BisectVerdict;
  duration_ms: number;
  /** 崩溃时诊断出的线索类别；没崩为空。 */
  categories: CrashCategory[];
  /** 这一轮的会话日志；没建成为 null。 */
  session_log: string | null;
}

/**
 * found：culprits 是仍能复现的最小一组，disable 是建议停用的全部文件（含依赖它们的 Mod），verified 为停用后复跑是否通过。
 * narrowed：轮数用完仍没收敛，嫌疑缩小到 suspects。window_closed：试跑中游戏被正常关闭。
 */
export type BisectConclusionDto =
  | { kind: "not_reproduced" }
  | { kind: "not_mod_related" }
  | { kind: "found"; culprits: string[]; disable: string[]; verified: boolean }
  | { kind: "narrowed"; suspects: string[] }
  | { kind: "window_closed" };

export interface CrashBisectReportDto {
  /** 排查时的游戏目录，与配置里的 game_dir 同一写法。不同游戏目录里可以有同名实例，结论只属于这一个目录里的。 */
  game_dir: string;
  version_id: string;
  /** 候选个数。 */
  candidates: number;
  conclusion: BisectConclusionDto;
  trials: BisectTrialDto[];
  /** 各轮会话日志所在目录；下次排查开始或落樱下次打开时删除。 */
  logs_dir: string;
}

export type BisectPhase = "copying" | "trial" | "cleaning";

export interface CrashBisectSnapshotDto {
  task_id: string;
  /** 同报告的 game_dir。 */
  game_dir: string;
  version_id: string;
  phase: BisectPhase;
  copy: { copied_bytes: number; total_bytes: number } | null;
  current: { index: number; kind: BisectTrialKind; enabled_count: number; suspects: number; running: boolean } | null;
  trials: BisectTrialDto[];
}

export type CrashBisectEventDto =
  | { state: "running"; snapshot: CrashBisectSnapshotDto }
  | { state: "finished"; task_id: string; report: CrashBisectReportDto }
  | { state: "failed"; task_id: string; game_dir: string; version_id: string; error: { code: string; message: string; detail?: unknown } }
  | { state: "cancelled"; task_id: string; version_id: string };

/**
 * 开始一次排查，结束时给出报告。已有排查报 bisect_busy（detail.task_id、version_id）；有游戏在加载或运行报 busy；
 * 实例被占报 instance_busy；原版实例或没有启用的 Mod 报 bisect_unsupported（detail.reason）；磁盘放不下副本报 bisect_no_space；
 * 某一轮起不来时报那次启动失败的码；cancel_task(taskId) 之后报 cancelled。
 */
export const startCrashBisect = (taskId: string, versionId: string): Promise<CrashBisectReportDto> =>
  invoke<CrashBisectReportDto>("start_crash_bisect", { taskId, versionId });

/** 进行中的排查；没有为 null。渲染进程重载后靠它找回。 */
export const crashBisectStatus = (): Promise<CrashBisectSnapshotDto | null> => invoke<CrashBisectSnapshotDto | null>("crash_bisect_status");

export const onCrashBisect = (handler: (event: CrashBisectEventDto) => void): Promise<UnlistenFn> =>
  listen<CrashBisectEventDto>(CRASH_BISECT_EVENT, handler);
