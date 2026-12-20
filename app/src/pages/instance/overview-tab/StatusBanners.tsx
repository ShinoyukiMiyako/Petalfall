import { motion, useIsPresent } from "framer-motion";
import { useRef, useState } from "react";
import {
  ACTION_ERROR,
  CRASH_COPY,
  crashCategoryLabel,
  lockReason,
  MODPACK_REIMPORT_COPY,
  REINSTALL_LOADER_LABEL,
  REPAIR_EXIT_COPY,
  sentence,
  TASK_STATUS_LABEL,
  taskPhaseText,
  unreadableHint,
} from "../../../copy/flows";
import { PACK_CHECK_COPY } from "../../../copy/pack-follow";
import type { InstanceSummary } from "../../../domain/adapt";
import { formatBytes, formatRelativeLabel, formatSpeed } from "../../../domain/format";
import type { TaskPhase } from "../../../domain/types";
import { canReinstallLoader, lostLoaderLibrary, repairRefusal, type RepairExit } from "../../../domain/rules";
import { useLaunch } from "../../../launch/useLaunch";
import { useCompletionHold, useDisplaySpeed, useFinishing } from "../../../lib/progress-display";
import { fade } from "../../../lib/motion";
import { useNav } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions, useLauncherSelector, useNow } from "../../../state/launcher";
import type { CrashReportDto } from "../../../state/queries/instance";
import { reimportRoute, type InstanceTab } from "../../../state/route";
import { activeInstallTask } from "../../../state/selectors";
import { isActiveTask, isStartedTask, progressTrack } from "../../../state/tasks";
import { Banner } from "../../../ui/Banner";
import { Button } from "../../../ui/Button";
import { ProgressBar } from "../../../ui/ProgressBar";
import { SmoothPercent } from "../../../ui/SmoothPercent";
import { HERO_COPY, OVERVIEW_COPY } from "../copy";
import styles from "../instance.module.css";
import type { InstanceOps } from "../ops";

export function FailedBanner({ inst }: { inst: InstanceSummary }) {
  const entry = useLaunch(inst.id);
  // 横幅退场淡出的那一小段里它仍挂着、仍随启动状态重渲染，而会话可能已经不是失败态：留着最后一份失败文案画完退场。
  // 文案对象每次渲染都新建，记在 ref 里而不是 state（state 会因引用变化在渲染期反复重设）
  const last = useRef(entry.failure);
  if (entry.failure !== null) last.current = entry.failure;
  const failure = last.current;
  if (failure === null) throw new Error("启动失败横幅需要失败会话的文案");
  const secondary = failure.secondary;
  return (
    <Banner
      tone="danger"
      icon="alert"
      title={OVERVIEW_COPY.failedTitle(failure.title)}
      actions={
        <>
          <Button onClick={() => entry.fix(failure.fix.kind)}>{failure.fix.label}</Button>
          {secondary !== null && (
            <Button variant="ghost" onClick={() => entry.fix(secondary.kind)}>
              {secondary.label}
            </Button>
          )}
        </>
      }
    >
      {failure.body}
    </Banner>
  );
}

/** report 为 null：报告还在读，标题按列表里的崩溃时刻先写出来，正文先写正在读取，报告到了原位换成诊断。 */
export function CrashBanner({ at, report, onTab }: { at: number | null; report: CrashReportDto | null; onTab(tab: InstanceTab): void }) {
  const now = useNow(30_000);
  // 等过报告的才让诊断正文淡入；挂载时报告就在的跟着横幅自己的入场
  const [waited, setWaited] = useState(report === null);
  if (report === null && !waited) setWaited(true);
  if (at === null) throw new Error("上次崩溃横幅需要崩溃时刻");
  const first = report === null ? undefined : report.diagnoses[0];
  const body =
    report === null
      ? OVERVIEW_COPY.crashBodyPending
      : first === undefined
        ? OVERVIEW_COPY.crashBodyNoClue
        : first.category === "manual_debug_crash"
          ? CRASH_COPY.manualNote
          : OVERVIEW_COPY.crashBody(crashCategoryLabel(first.category));
  return (
    <Banner
      tone="danger"
      icon="bug"
      title={OVERVIEW_COPY.crashTitle(formatRelativeLabel(at, now))}
      actions={<Button onClick={() => onTab("crash")}>{OVERVIEW_COPY.viewCrash}</Button>}
    >
      <motion.span key={report === null ? "pending" : "report"} initial={report !== null && waited ? { opacity: 0 } : false} animate={{ opacity: 1, transition: fade.in }}>
        {body}
      </motion.span>
    </Banner>
  );
}

/** exit：rules 的 repairExit，修得好为 null；整合包没导入完的由 ReimportBanner 画，不进这里。 */
export function BrokenBanner({ inst, reason, exit, ops }: { inst: InstanceSummary; reason: string; exit: Exclude<RepairExit, { kind: "reimport" }> | null; ops: InstanceOps }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const [rescanning, setRescanning] = useState(false);
  const [renaming, setRenaming] = useState(false);
  // 补全修不好：不给修复按钮，正文写补全被拒的那一句，按钮照剩下的出路给。重装加载器走的也是补全，同样会被拒，所以排在它前面判
  if (exit !== null) {
    const refusal = repairRefusal(inst);
    if (refusal === null) throw new Error(`实例 ${inst.id} 补全修不好，却没有被拒的原因`);
    if (exit.kind === "rescan") {
      // 版本 JSON 读不出来时文件可能完好：放开占用或修好权限后重读列表就读得出来，不在这里引人删除（删除照旧在头图菜单与设置页）。
      // 还带着未完成标记的，重读不动标记，读得出来以后照样判成要修复，提示不能说扫描就恢复
      const rescan = () => {
        setRescanning(true);
        void run(() => actions.refreshInstances(), ACTION_ERROR.refreshInstances).then(() => setRescanning(false));
      };
      return (
        <Banner
          tone="warn"
          icon="alert"
          title={OVERVIEW_COPY.unreadableTitle}
          actions={
            <Button icon="refresh" loading={rescanning} onClick={rescan}>
              {REPAIR_EXIT_COPY.rescan}
            </Button>
          }
        >
          {OVERVIEW_COPY.unreadableBody(sentence(refusal), unreadableHint(inst.incomplete !== null))}
        </Banner>
      );
    }
    // 目录里有一份改个名就认得出的版本 JSON：改名不丢数据，排在前面；删除会把存档一起移进回收站，退到次一级的样式
    const to = exit.kind === "rename" ? exit.to : null;
    // 改名目标是后端按盘上的目录查重给的，排队中还没建出目录的新建、导入占位项它看不到：与设置页、头图的改名同一份校验，
    // 此刻改不成就带原因禁用，不让玩家点了才弹错误。名字校验的原因排在锁前面，与实例库横幅的改名一致：名字是状态容器发请求
    // 之前先拒的，锁放开了照样改不成，先说锁会让玩家白等
    const renameLock = lockReason(ops.locks.rename, "rename");
    const toError = to === null ? null : ops.nameError(to);
    const renameReason = toError !== null ? toError : renameLock;
    const rename = (name: string) => {
      setRenaming(true);
      void ops.rename(name).then(() => setRenaming(false));
    };
    return (
      <Banner
        tone="warn"
        icon="alert"
        title={OVERVIEW_COPY.unrepairableTitle}
        actions={
          <>
            {to !== null && (
              <Button icon="edit" loading={renaming} disabledReason={renameReason} onClick={() => rename(to)}>
                {REPAIR_EXIT_COPY.rename(to)}
              </Button>
            )}
            <Button variant={to === null ? "danger" : "ghost"} icon="trash" disabledReason={lockReason(ops.locks.delete, "delete")} onClick={ops.remove}>
              {HERO_COPY.delete}
            </Button>
          </>
        }
      >
        {OVERVIEW_COPY.unrepairableBody(refusal)}
      </Banner>
    );
  }
  // 原因写着要重新安装加载器时按钮照着说：普通的「修复实例」看上去又是刚失败过的那件事
  const reinstall = lostLoaderLibrary(inst) && canReinstallLoader(inst);
  return (
    <Banner
      tone="warn"
      icon="alert"
      title={OVERVIEW_COPY.brokenTitle}
      actions={
        reinstall ? (
          <Button icon="wrench" disabledReason={lockReason(ops.locks.repair, "reinstallLoader")} onClick={ops.reinstallLoader}>
            {REINSTALL_LOADER_LABEL}
          </Button>
        ) : (
          <Button icon="wrench" disabledReason={ops.repairReason} onClick={ops.repair}>
            {OVERVIEW_COPY.repair}
          </Button>
        )
      }
    >
      {reason}
    </Banner>
  );
}

/**
 * 整合包没导入完：补全补不回来，横幅改给重新导入与删除。正文是重新导入的说明，与 repairRefusal、导出移动的禁用原因同一句：
 * 损坏原因会随版本 JSON 在不在变成「缺少版本 JSON」之类，不提整合包，玩家看不出为什么叫他重新导入。
 */
export function ReimportBanner({ inst, ops }: { inst: InstanceSummary; ops: InstanceOps }) {
  const { go } = useNav();
  return (
    <Banner
      tone="warn"
      icon="alert"
      title={OVERVIEW_COPY.brokenTitle}
      actions={
        <>
          <Button icon="modpack" onClick={() => go(reimportRoute(inst))}>
            {MODPACK_REIMPORT_COPY.reimport}
          </Button>
          <Button variant="danger" icon="trash" disabledReason={lockReason(ops.locks.delete, "delete")} onClick={ops.remove}>
            {MODPACK_REIMPORT_COPY.deleteInstance}
          </Button>
        </>
      }
    >
      {MODPACK_REIMPORT_COPY.note}
    </Banner>
  );
}

export function CheckingBanner({ inst }: { inst: InstanceSummary }) {
  const entry = useLaunch(inst.id);
  return (
    <Banner
      tone="info"
      icon="refresh"
      title={PACK_CHECK_COPY.title}
      actions={
        <>
          <Button variant="ghost" onClick={entry.skipCheck}>
            {PACK_CHECK_COPY.skip}
          </Button>
          <Button variant="ghost" onClick={entry.cancelCheck}>
            {PACK_CHECK_COPY.cancel}
          </Button>
        </>
      }
    >
      {PACK_CHECK_COPY.checking}
    </Banner>
  );
}

/**
 * 安装横幅的收尾。横幅画着的任务完成时，进度条与百分数先推满、停一拍（lib/progress-display 的 useFinishing）再交给调用方退场，
 * 不在完成的那一刻连同进度一起撤走。完成之后调用方仍挂着横幅时（概览要等实例列表重读才知道装好了），接着画这个已完成的任务，
 * 不翻回「排队中」。横幅只认本实例写整个目录的任务（新建、导入、补全）：装 Mod、导出整合包排在补全前面时，取第一个活动任务
 * 会把它们的进度画成安装。
 * shown：调用方按自己的条件此刻要不要横幅。返回 holding（不论 shown，横幅画着的任务正在收尾）与 held（横幅没有进行中的任务时
 * 接着画的那个已完成任务）。只订阅任务的 id 与完成时刻，不随进度重渲染。
 */
export function useInstallingBanner(instanceId: string, shown: boolean): { holding: boolean; held: string | null } {
  const activeId = useLauncherSelector((s) => {
    const task = activeInstallTask(s, instanceId);
    return task === null ? null : task.id;
  });
  const [lastId, setLastId] = useState<string | null>(null);
  if (shown && activeId !== null && activeId !== lastId) setLastId(activeId);
  const finishedAt = useLauncherSelector((s) => {
    if (lastId === null) return null;
    const task = s.tasks.find((t) => t.id === lastId);
    if (task === undefined || task.status !== "done") return null;
    if (task.finishedAt === null) throw new Error(`已完成的任务 ${task.id} 没有完成时刻`);
    return task.finishedAt;
  });
  const finishing = useFinishing(lastId === null || finishedAt === null ? [] : [{ id: lastId, finishedAt }], useCompletionHold());
  const holding = lastId !== null && finishing.has(lastId);
  // 横幅撤下、收尾也过了就忘掉：之后后端单独报「安装中」（没有前端任务）时横幅照常写排队中，不拿很久以前的任务充数
  if (!shown && !holding && lastId !== null) setLastId(null);
  return { holding, held: finishedAt === null ? null : lastId };
}

/**
 * held：本实例没有进行中的写整个目录的任务时接着画的那个已完成任务（见 useInstallingBanner），按进行中、满格画。
 * 装 Mod、导出整合包不算：它们排在补全前面时，取第一个活动任务会把它们的标题与进度画成安装。
 */
export function InstallingBanner({ instanceId, held }: { instanceId: string; held: string | null }) {
  const { go } = useNav();
  // 退场中的这一条，props 停在撤下之前的那次渲染。减少动画时没有收尾那一拍，那次的 held 还是空的，任务一完成本实例又没有
  // 进行中的任务了，淡出的这一下会翻成排队中、进度回 0：所以记住自己画过的任务，退场时它完成了就接着按满格画它。
  // 在场时不用它：退场途中被叫回来（同一个 key 复用的是这一份）而没有任务时照常写排队中，不拿撤下之前的任务充数
  const present = useIsPresent();
  const [seen, setSeen] = useState<string | null>(null);
  // 进度每个任务约 100 ms 一次：横幅自己订阅本实例写整个目录的任务，页面拿到的启动视图里的任务进度可能是旧的
  const task = useLauncherSelector((s) => {
    const active = activeInstallTask(s, instanceId);
    if (active !== null) return active;
    const id = held !== null ? held : present ? null : seen;
    if (id === null) return null;
    const done = s.tasks.find((t) => t.id === id);
    return done === undefined || done.status !== "done" ? null : done;
  });
  if (task !== null && isActiveTask(task) && task.id !== seen) setSeen(task.id);
  const finished = task !== null && task.status === "done";
  const running = task !== null && (isStartedTask(task) || finished);
  const paused = task !== null && task.status === "paused";
  // 完成时后端把速度归零：收尾那一拍接着显示完成前的速度，进度推满的同时文字不跳成 0
  const lastSpeed = useRef(0);
  if (task !== null && task.status === "running") lastSpeed.current = task.speedBps;
  const title = task === null ? OVERVIEW_COPY.queuedTitle : task.title;
  const track = task === null ? undefined : progressTrack(task);
  const progress = finished ? 1 : running ? task.progress : 0;
  return (
    <Banner tone="info" icon="download" title={title} actions={<Button variant="ghost" onClick={() => go({ page: "tasks" })}>{OVERVIEW_COPY.viewTasks}</Button>}>
      <div className={styles.bannerProgress}>
        {/* 排队可能很久：静态空轨道，不放常驻的不定进度动画 */}
        <ProgressBar value={progress} tone={paused ? "warn" : "info"} size="sm" track={track} label={title} />
        <span className={styles.num}>
          {running && track !== undefined ? (
            <>
              {/* 百分数与进度条同一份平滑（同一个 track） */}
              <SmoothPercent value={progress} track={track} />
              <InstallTail speedBps={finished ? lastSpeed.current : task.speedBps} paused={paused} totalBytes={task.totalBytes} phase={task.phase} />
            </>
          ) : (
            OVERVIEW_COPY.queuedBody
          )}
        </span>
      </div>
    </Banner>
  );
}

/**
 * 安装横幅百分数后面的那段：速度与总量，分步的任务写当前步骤与速度。速度按固定间隔换字、带平滑，不随每 100 ms 的上报跳
 * （lib/progress-display 的 useDisplaySpeed）。节拍放在这一小段里：定时器到点补字时只重画这段文字，整条横幅不跟着重渲染。
 */
/** 暂停着时速度那一格写「已暂停」：没有速度可言。 */
function InstallTail({ speedBps, paused, totalBytes, phase }: { speedBps: number; paused: boolean; totalBytes: number | null; phase: TaskPhase | null }) {
  const shown = formatSpeed(useDisplaySpeed(speedBps));
  const speed = paused ? TASK_STATUS_LABEL.paused : shown;
  return phase === null
    ? OVERVIEW_COPY.installProgressTail(speed, totalBytes === null ? null : formatBytes(totalBytes))
    : OVERVIEW_COPY.installStepProgressTail(taskPhaseText(phase, "long"), speed);
}
