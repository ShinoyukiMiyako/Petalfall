// 崩溃排查的假后端：不复制文件、不起游戏，按剧本依次推复制进度、各轮开始、运行、判定后的快照，最后推结局。
// 占用与后端同序：排查独占、实例锁（原实例 modifying，继承链上的基底 inherited）、登记任务，之后才查实例的前提。
// 默认剧本按实例此刻启用的 jar 编出「找到 1 个、复跑通过」；测试用 setMockBisectScript 换结论与各轮，
// 用 setMockBisectHold 让每一轮停在运行中，看试跑中的界面与停止。
// 游戏占用不在这里模拟：启动 mock 的会话表不对外开放，排查期间启动游戏、游戏运行时开始排查都不报 busy。

import type { CrashCategory } from "../../diagnostics";
import {
  CRASH_BISECT_EVENT,
  type BisectConclusionDto,
  type BisectTrialDto,
  type BisectVerdict,
  type CrashBisectEventDto,
  type CrashBisectReportDto,
  type CrashBisectSnapshotDto,
} from "../../crash-bisect";
import { CANCELLED_ERROR_CODE, IpcError } from "../../errors";
import { byCodeUnit } from "../catalog";
import { emitMockEvent } from "../events";
import type { MockArgs, MockHandlers } from "../types";
import { mockGameDir } from "./config";
import { acquireMockInstanceWithBases, mockInheritanceChain, requireMockInstanceId } from "./instances";
import { mockInstance } from "./mods";
import { beginMockTask, endMockTask, isMockTaskCancelled } from "./tasks";

const START = "start_crash_bisect";

/** 假副本的字节数，复制进度分四步推完。 */
const MOCK_COPY_BYTES = 1_288_490_189;
const COPY_STEPS = 4;

/** 停住的一轮多久看一次放行、取消与复位。 */
const HOLD_POLL_MS = 10;

/** 各轮的用时：复现与连带失败按崩溃时刻算；通过按 max(2 × 崩溃时刻, 崩溃时刻 + 60 秒) 的时限算。 */
const TRIAL_DURATION_MS: Readonly<Record<BisectVerdict, number>> = {
  reproduced: 41_000,
  passed: 101_000,
  other_failure: 37_000,
};

/** 默认剧本里复现时诊断出的线索。 */
const DEFAULT_CLUES: readonly CrashCategory[] = ["mixin_failure"];

/** 与后端 BisectUnsupportedReason::describe 一致。 */
const UNSUPPORTED_TEXT = {
  no_loader: "未安装加载器",
  no_enabled_mods: "没有已启用的 Mod",
} as const;

type UnsupportedReason = keyof typeof UNSUPPORTED_TEXT;

export interface MockBisectScript {
  conclusion: BisectConclusionDto;
  /** 依次推出的各轮，index 与 duration 由 mock 补。 */
  trials: readonly Pick<BisectTrialDto, "kind" | "verdict" | "enabled_count" | "categories">[];
  /** 给了就在最后一轮之后以它失败。 */
  failWith?: { code: string; message: string; detail?: Record<string, unknown> };
}

type ScriptTrial = MockBisectScript["trials"][number];

interface MockBisectRun {
  taskId: string;
  /** 开始时的游戏目录：之后切换目录，快照、报告与失败照样带这一个。 */
  gameDir: string;
  versionId: string;
  /** 开始时的复位代数：复位之后这一次排查停在原地，不再碰别的领域已回到种子的状态。 */
  generation: number;
  /** 最近一份快照；登记之后、第一条进度之前是复制阶段的空快照，与后端登记时建好的那份一致。 */
  snapshot: CrashBisectSnapshotDto;
}

let script: MockBisectScript | null = null;
let holdTrials = false;
/** 正停在运行中的那一轮；没有为 null。 */
let heldGate: { released: boolean } | null = null;
let active: MockBisectRun | null = null;
let generation = 0;

/** 下一次排查的剧本，开始时取走、只用一次；null 恢复默认（基准复现、全部停用通过、两轮二分、复跑通过，找到 1 个）。 */
export function setMockBisectScript(next: MockBisectScript | null): void {
  script = next === null ? null : (JSON.parse(JSON.stringify(next)) as MockBisectScript);
}

/** 打开后每一轮停在 running 快照上，等 releaseMockBisectTrial 放行一轮；关着时一口气跑完。 */
export function setMockBisectHold(hold: boolean): void {
  holdTrials = hold;
}

export function releaseMockBisectTrial(): void {
  if (heldGate === null) throw new Error("mock：没有停在运行中的一轮可放行");
  heldGate.released = true;
  heldGate = null;
}

// 与后端对齐：缺参数或类型不对是 Tauri 自身的参数错误（纯字符串，前端归为 unknown）。
function stringArg(args: MockArgs, key: string): string {
  const value = args[key];
  if (typeof value !== "string") throw new IpcError("unknown", `invalid args \`${key}\` for command \`${START}\``);
  return value;
}

function emit(event: CrashBisectEventDto): void {
  emitMockEvent(CRASH_BISECT_EVENT, event);
}

/** 换上新的快照并整份推出去，与后端每条进度都带整份快照一致。 */
function publish(run: MockBisectRun, patch: Partial<CrashBisectSnapshotDto>): void {
  run.snapshot = { ...run.snapshot, ...patch };
  emit({ state: "running", snapshot: run.snapshot });
}

/** 复位之后永远停在这里：别的领域已回到种子，再放开占用、注销任务或推事件都会碰到不属于这次排查的状态。 */
async function stayIfStale(run: MockBisectRun): Promise<void> {
  if (run.generation !== generation) await new Promise<never>(() => undefined);
}

/** 每推一步之前：让出一拍；被取消就先推清理阶段的快照再以 cancelled 拒绝，与后端删掉副本后才报取消同序。 */
async function step(run: MockBisectRun): Promise<void> {
  await Promise.resolve();
  await stayIfStale(run);
  if (!isMockTaskCancelled(run.taskId)) return;
  publish(run, { phase: "cleaning", copy: null, current: null });
  throw new IpcError(CANCELLED_ERROR_CODE, "已取消");
}

/** 停在运行中的这一轮，直到放行、关掉停顿、被取消或复位；cancel_task 不通知谁，只能轮询。 */
async function holdTrial(run: MockBisectRun): Promise<void> {
  if (!holdTrials) return;
  const gate = { released: false };
  heldGate = gate;
  while (!gate.released && holdTrials && !isMockTaskCancelled(run.taskId) && run.generation === generation) {
    await new Promise<void>((resolve) => setTimeout(resolve, HOLD_POLL_MS));
  }
  if (heldGate === gate) heldGate = null;
}

function unsupported(versionId: string, reason: UnsupportedReason): IpcError {
  return new IpcError("bisect_unsupported", `实例 ${versionId} 无法排查崩溃：${UNSUPPORTED_TEXT[reason]}`, { id: versionId, reason });
}

/**
 * 与后端同一口径查前提：id 不合法报 invalid_argument，实例不存在或损坏报 version_not_installed，没装加载器或 mods 里没有
 * 启用的 jar 报 bisect_unsupported。返回候选（启用的 jar），按文件名排序。
 */
function candidatesOf(versionId: string): string[] {
  requireMockInstanceId(versionId);
  const instance = mockInstance(versionId);
  if (instance.loaders.length === 0) throw unsupported(versionId, "no_loader");
  const jars = instance.files.map((file) => file.file_name).filter((name) => name.endsWith(".jar"));
  if (jars.length === 0) throw unsupported(versionId, "no_enabled_mods");
  return jars.sort(byCodeUnit);
}

/** 默认剧本：基准复现、全部停用通过、两轮二分、复跑通过，元凶是排在最前的那个候选。 */
function defaultScript(candidates: readonly string[]): MockBisectScript {
  const culprit = candidates[0];
  const count = candidates.length;
  return {
    conclusion: { kind: "found", culprits: [culprit], disable: [culprit], verified: true },
    trials: [
      { kind: "baseline", verdict: "reproduced", enabled_count: count, categories: [...DEFAULT_CLUES] },
      { kind: "no_mods", verdict: "passed", enabled_count: 0, categories: [] },
      { kind: "search", verdict: "reproduced", enabled_count: Math.ceil(count / 2), categories: [...DEFAULT_CLUES] },
      { kind: "search", verdict: "reproduced", enabled_count: 1, categories: [...DEFAULT_CLUES] },
      { kind: "verify", verdict: "passed", enabled_count: count - 1, categories: [] },
    ],
  };
}

/** 嫌疑范围的大小：二分复现时缩到这一轮启用的个数，没复现时去掉这一轮启用的那些。mock 不建依赖图，只让数字的走向像真的。 */
function narrow(suspects: number, trial: ScriptTrial): number {
  if (trial.kind !== "search") return suspects;
  if (trial.verdict === "reproduced") return Math.max(trial.enabled_count, 1);
  return Math.max(suspects - trial.enabled_count, 1);
}

async function drive(run: MockBisectRun, scripted: MockBisectScript | null): Promise<CrashBisectReportDto> {
  const candidates = candidatesOf(run.versionId);
  const plan = scripted ?? defaultScript(candidates);
  const logsDir = `${run.gameDir}\\.petalfall\\bisect\\trials`;
  for (let done = 1; done <= COPY_STEPS; done++) {
    await step(run);
    publish(run, { phase: "copying", copy: { copied_bytes: Math.round((MOCK_COPY_BYTES * done) / COPY_STEPS), total_bytes: MOCK_COPY_BYTES } });
  }
  let suspects = candidates.length;
  const trials: BisectTrialDto[] = [];
  for (const [offset, trial] of plan.trials.entries()) {
    const index = offset + 1;
    const current = { index, kind: trial.kind, enabled_count: trial.enabled_count, suspects, running: false };
    await step(run);
    publish(run, { phase: "trial", copy: null, current });
    await step(run);
    publish(run, { current: { ...current, running: true } });
    await holdTrial(run);
    await step(run);
    trials.push({
      index,
      kind: trial.kind,
      enabled_count: trial.enabled_count,
      verdict: trial.verdict,
      duration_ms: TRIAL_DURATION_MS[trial.verdict],
      categories: [...trial.categories],
      session_log: `${logsDir}\\${index}\\latest.log`,
    });
    publish(run, { current: null, trials: [...trials] });
    suspects = narrow(suspects, trial);
  }
  await step(run);
  publish(run, { phase: "cleaning", copy: null, current: null });
  if (plan.failWith !== undefined) throw new IpcError(plan.failWith.code, plan.failWith.message, plan.failWith.detail);
  return { game_dir: run.gameDir, version_id: run.versionId, candidates: candidates.length, conclusion: plan.conclusion, trials, logs_dir: logsDir };
}

/** CommandError 的序列化：没有 detail 时整个键都不写。 */
function errorBody(error: IpcError): { code: string; message: string; detail?: unknown } {
  return error.detail === undefined ? { code: error.code, message: error.message } : { code: error.code, message: error.message, detail: error.detail };
}

async function startCrashBisect(args: MockArgs): Promise<CrashBisectReportDto> {
  const taskId = stringArg(args, "taskId");
  const versionId = stringArg(args, "versionId");
  if (active !== null) {
    throw new IpcError("bisect_busy", `实例 ${active.versionId} 正在排查崩溃，同一时间只能进行一次排查`, {
      task_id: active.taskId,
      version_id: active.versionId,
    });
  }
  const hold = acquireMockInstanceWithBases(versionId, "modifying", mockInheritanceChain(versionId));
  try {
    beginMockTask(taskId);
  } catch (error) {
    hold.release();
    throw error;
  }
  const scripted = script;
  script = null;
  const gameDir = mockGameDir();
  const run: MockBisectRun = {
    taskId,
    gameDir,
    versionId,
    generation,
    snapshot: { task_id: taskId, game_dir: gameDir, version_id: versionId, phase: "copying", copy: null, current: null, trials: [] },
  };
  active = run;
  // 先注销任务、放开实例、清掉进行中的排查，再推结局：前端收到结局时 crash_bisect_status 已是 null，原实例也已能改动。
  const settle = () => {
    endMockTask(taskId);
    hold.release();
    active = null;
  };
  let report: CrashBisectReportDto;
  try {
    report = await drive(run, scripted);
  } catch (error) {
    settle();
    if (!(error instanceof IpcError)) throw error;
    emit(
      error.code === CANCELLED_ERROR_CODE
        ? { state: "cancelled", task_id: taskId, version_id: versionId }
        : { state: "failed", task_id: taskId, game_dir: gameDir, version_id: versionId, error: errorBody(error) },
    );
    throw error;
  }
  settle();
  emit({ state: "finished", task_id: taskId, report });
  return report;
}

export const handlers: MockHandlers = {
  start_crash_bisect: startCrashBisect,
  crash_bisect_status: () => (active === null ? null : active.snapshot),
};

export function reset(): void {
  script = null;
  holdTrials = false;
  heldGate = null;
  active = null;
  generation += 1;
}
