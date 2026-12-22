// 从状态容器的会话与任务读出状态岛引擎的输入快照。会话的说法沿用状态岛现有的阶段与结束文案，
// 任务的标题与阶段说法沿用下载快览对同一个任务的取法，图标用下载任务页按类别给的那枚。

import { PHASE_LABEL, SESSION_COPY, STOPPED_LABEL, taskPhaseText } from "../../copy/flows";
import { TASK_STATUS_LABEL } from "../../copy/tasks";
import { KIND_ICON } from "../../domain/task-icons";
import type { Task } from "../../domain/types";
import type { SessionState } from "../../state/session";
import { DOWNLOADS_WHEN_RUNNING, shownKind, titleWithInstance } from "../../state/tasks";
import type { Activities, AlertActivity, EndedActivity, GameActivity, LaunchActivity, TaskActivity } from "./activity";

export interface SourceInput {
  readonly sessions: readonly SessionState[];
  readonly tasks: readonly Task[];
  /** 实例的显示名。实例可能先于会话被删除，查不到时由调用方给实例 id。 */
  instanceName(id: string): string;
  /** 玩家点了取消或结束、还没停下的会话 id（会话的 taskId）。 */
  readonly stopping: ReadonlySet<string>;
}

function byKey<T>(items: readonly T[], key: (item: T) => number): T[] {
  // sort 是稳定的：同一时刻的两条保持状态容器里的先后
  return [...items].sort((a, b) => key(a) - key(b));
}

function runningSinceOf(session: SessionState): number {
  if (session.runningSince === null) throw new Error(`运行中的会话 ${session.taskId} 没有进入运行的时刻`);
  return session.runningSince;
}

function startedAtOf(task: Task): number {
  if (task.startedAt === null) throw new Error(`进行中的任务 ${task.id} 没有开始时刻`);
  return task.startedAt;
}

function endedLabel(session: SessionState): string {
  if (session.stopReason === null) throw new Error(`已结束的会话 ${session.taskId} 没有结束原因`);
  return STOPPED_LABEL[session.stopReason];
}

/** 本局玩了多久：从进入运行到结束。取消的启动没进过游戏；启动途中游戏进程就退出的，退出时补记的进入运行时刻就是结束时刻，记 0。 */
function playedMs(session: SessionState): number | null {
  return session.runningSince === null ? null : session.phaseSince - session.runningSince;
}

/** 启动期间可能出现的全部阶段名：三个加载阶段，加玩家点了取消后的「正在结束」。文案表按界面语言选定，这份跟着它。 */
const LAUNCH_LABEL_SET: readonly string[] = [PHASE_LABEL.preparing, PHASE_LABEL.downloading, PHASE_LABEL.launching, SESSION_COPY.stopping];

/** 与下载任务页数「下载中」同一判断：备份、移动实例这类本地读写的任务只是同走一条队列，速度字段不是下载速度。 */
function speedOf(task: Task): number | null {
  return DOWNLOADS_WHEN_RUNNING[task.kind] ? task.speedBps : null;
}

/** 与下载快览的任务行同一取法：报了步骤的写第几步做什么，没报的写任务自己的详情。 */
function taskLabel(task: Task): string {
  return task.phase === null ? task.detail : taskPhaseText(task.phase, "short");
}

/**
 * 先后：启动按开始的时刻，运行按进入运行的时刻，进行中的任务按开始运行的时刻；已结束与警报按进入结束态的时刻，
 * 引擎取最新的一条时就是最后一条。
 */
export function readActivities(input: SourceInput): Activities {
  const { sessions, tasks, instanceName, stopping } = input;
  const launches: { at: number; item: LaunchActivity }[] = [];
  const games: { at: number; item: GameActivity }[] = [];
  const ended: { at: number; item: EndedActivity }[] = [];
  const alerts: { at: number; item: AlertActivity }[] = [];
  for (const session of sessions) {
    const base = { sessionId: session.taskId, instanceId: session.instanceId, title: instanceName(session.instanceId) };
    const ending = stopping.has(session.taskId);
    switch (session.phase) {
      case "preparing":
      case "downloading":
      case "launching":
        launches.push({ at: session.startedAt, item: { ...base, label: ending ? SESSION_COPY.stopping : PHASE_LABEL[session.phase], labelSet: LAUNCH_LABEL_SET, progress: session.progress } });
        break;
      case "running": {
        const since = runningSinceOf(session);
        games.push({ at: since, item: { ...base, label: ending ? SESSION_COPY.stopping : SESSION_COPY.runningLabel, since } });
        break;
      }
      case "stopped":
        ended.push({ at: session.phaseSince, item: { ...base, label: endedLabel(session), elapsedMs: playedMs(session) } });
        break;
      case "failed":
      case "crashed":
        alerts.push({ at: session.phaseSince, item: { ...base, label: PHASE_LABEL[session.phase] } });
        break;
      default: {
        const unknown: never = session.phase;
        throw new Error(`认不出的会话阶段 ${String(unknown)}`);
      }
    }
  }
  const ordered = <T>(entries: readonly { at: number; item: T }[]): T[] => byKey(entries, (e) => e.at).map((e) => e.item);

  return {
    launches: ordered(launches),
    games: ordered(games),
    ended: ordered(ended),
    alerts: ordered(alerts),
    tasks: ordered(
      tasks
        .filter((t) => t.status === "running")
        .map((t): { at: number; item: TaskActivity } => ({
          at: startedAtOf(t),
          item: { taskId: t.id, title: titleWithInstance(t), icon: KIND_ICON[shownKind(t)], label: taskLabel(t), doneLabel: TASK_STATUS_LABEL.done, progress: t.progress, speed: speedOf(t) },
        })),
    ),
    queued: tasks.filter((t) => t.status === "queued").length,
    finished: new Set(tasks.filter((t) => t.status === "done").map((t) => t.id)),
  };
}
