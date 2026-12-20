// 启动状态岛：标题栏中列的入口。收起态由 IslandOutline 按引擎的视图画，这里只管点开后的内容：面板只有一局时直接是这一局
// （阶段清单、最近 4 行日志、动作）；多于一行时先列各局与下载任务，点一行进入那一局的详情。动作都带那一局的会话 id，
// 经状态容器的会话动作与外层统一错误处理执行。
//
// 详情里列表与单局详情是上下两层：进到一局从右边滑入、回到列表从左边滑入，旧的一层同帧撤掉；
// 列表的行增删留在流里淡入淡出，退场播完才离开布局。
//
// 退场动画期间外层拿到的会话是最后一帧的快照：显示按快照画；会话可能因为实例被删除而清空，
// 所以这里只按 id 查实例、查不到时退回 id 显示，不读必然存在的实例。
//
// 游戏日志每 100 ms 一批。状态岛按会话除日志以外的字段订阅，收起时日志怎么来都不重渲染；
// 展开后的最近几行由 LatestLogs 自己订阅，只有它跟着换。

import { AnimatePresence, motion, useIsPresent, useReducedMotionConfig, type MotionValue } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useMemo, useReducer, useRef, useState } from "react";
import { Icon } from "../art/Icon";
import { InstanceBlock } from "../art/iso/InstanceBlock";
import { ACTION_ERROR, CONFIRM_COPY, LAUNCH_COPY, LAUNCH_STAGES, PHASE_LABEL, SESSION_COPY, STOPPED_LABEL, failureCopy, type FailureFixKind } from "../copy/flows";
import type { InstanceSummary } from "../domain/adapt";
import { clock, formatElapsed, formatSpeed, percent } from "../domain/format";
import { instanceCover } from "../launch/cover";
import { useBlockCatalog } from "../mc/catalog";
import { useLaunchHost } from "../launch/host";
import { sessionDetail, sessionPhaseLabel } from "../launch/launchView";
import { fade, faceSwap, lineSwap, lineSwapFade, stepPane, stepPaneFade } from "../lib/motion";
import { useReflow } from "../lib/reflow";
import { useCompletionHold, useDisplaySpeed, useFinishing, type FinishedItem } from "../lib/progress-display";
import { playTween } from "../lib/slide";
import { useInsertItem } from "../lib/useInsertItem";
import { useMounted } from "../lib/useMounted";
import { usePaintedOnce } from "../lib/usePaintedOnce";
import { useLauncherActions, useLauncherSelector } from "../state/launcher";
import { findInstance, focusSession, sessionById } from "../state/selectors";
import { DOWNLOAD_STAGE, isLoadingPhase, type SessionState } from "../state/session";
import { Appear } from "../ui/Appear";
import { Button } from "../ui/Button";
import { useSmoothProgress } from "../ui/ProgressBar";
import { ProgressRing } from "../ui/ProgressRing";
import { PercentOf } from "../ui/SmoothPercent";
import { ISLAND_COPY } from "../copy/shell";
import styles from "./StatusIsland.module.css";
import { IslandOutline } from "./island/IslandOutline";
import { useIslandEngine } from "./island/useIslandEngine";
import type { Face, LeadSlot } from "../lib/island/types";
import type { Task } from "../domain/types";
import { ICON_PATHS, type IconName } from "../art/icon-paths";
import type { Row } from "../lib/island/types";
import { useNav, useShell } from "./shell";

export type IslandTone = "loading" | "running" | "danger" | "neutral";

export function islandTone(session: SessionState): IslandTone {
  if (isLoadingPhase(session.phase)) return "loading";
  if (session.phase === "running") return "running";
  if (session.phase === "failed" || session.phase === "crashed") return "danger";
  return "neutral";
}

export interface IslandSecond {
  /** 阶段文字。 */
  label: string | null;
  /** 百分比或计时。 */
  value: string | null;
}

/** 列表一行的阶段文字：加载阶段「准备中 37%」（封顶 99%），运行「已运行 mm:ss」。 */
export function islandSecond(session: SessionState, now: number, stopping: boolean): IslandSecond {
  const phase = session.phase;
  if (stopping && (isLoadingPhase(phase) || phase === "running")) return { label: SESSION_COPY.stopping, value: null };
  if (isLoadingPhase(phase)) return { label: PHASE_LABEL[phase], value: percent(session.progress, true) };
  switch (phase) {
    case "running": {
      if (session.runningSince === null) throw new Error("running 会话缺少运行起点");
      return { label: SESSION_COPY.runningLabel, value: formatElapsed(now - session.runningSince) };
    }
    case "stopped": {
      if (session.stopReason === null) throw new Error("stopped 会话缺少结束原因");
      return { label: STOPPED_LABEL[session.stopReason], value: null };
    }
    case "failed":
      return { label: PHASE_LABEL.failed, value: null };
    case "crashed":
      return { label: PHASE_LABEL.crashed, value: null };
  }
}

export function islandSecondText(second: IslandSecond): string {
  return [second.label, second.value].filter((part): part is string => part !== null).join(" ");
}

/**
 * 会话除日志以外的字段都相同（两边都没有会话也算）。拿到的会话快照里日志可能是旧的：状态岛除 LatestLogs 外都不读日志。
 */
function sameSessionExceptLogs(a: SessionState | null, b: SessionState | null): boolean {
  if (a === b) return true;
  if (a === null || b === null) return false;
  for (const key of Object.keys(a) as (keyof SessionState)[]) {
    if (key !== "logs" && !Object.is(a[key], b[key])) return false;
  }
  return true;
}

function sameSessionsExceptLogs(a: readonly SessionState[], b: readonly SessionState[]): boolean {
  return a.length === b.length && a.every((s, i) => sameSessionExceptLogs(s, b[i]));
}

/** 实例可能先于会话消失（刚被删除，会话还在退场）：查不到实例时退回 id 显示。 */
function instanceName(session: SessionState, instance: InstanceSummary | undefined): string {
  return instance === undefined ? session.instanceId : instance.name;
}

export function StatusIsland() {
  // 常驻挂载：显示什么由引擎的视图定，没有东西时渲染器自己不画。会话按除日志以外的字段比较，日志批次不让状态岛重渲染
  const sessions = useLauncherSelector((s) => s.sessions, sameSessionsExceptLogs);
  const tasks = useLauncherSelector((s) => s.tasks);
  const instances = useLauncherSelector((s) => s.instances);
  return <Island sessions={sessions} tasks={tasks} instances={instances} />;
}

/**
 * 「已运行 mm:ss」用的当前时刻：只在运行中每秒走一次。其余阶段显示的内容与此刻无关，不挂计时器，
 * 免得停在加载、失败或崩溃的状态岛每秒白白重渲染。进入运行时立即取一次，不沿用挂载时的旧时刻。
 */
function useRunningNow(running: boolean): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    if (!running) return;
    setNow(Date.now());
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [running]);
  return now;
}

/**
 * 列表与单局详情互换后焦点落在哪：点进一局落在「返回列表」，返回时落回刚才那一行；正在看的那一局被拿掉、自动退回列表时
 * 那一行已经不在，落在列表的第一行。
 */
type SwapFocus = { to: "back" } | { to: "row"; taskId: string } | { to: "first" };

/** 详情的哪一层：多于一局时的列表，或一局的详情。 */
type DetailView = "list" | "detail";

/** 新的一层从哪边进来：进到一局的详情为 1（从右边），回到列表为 -1（从左边），浮层打开时的第一层为 0（跟着浮层入场，不另外滑）。 */
type LayerDir = 1 | -1 | 0;

/**
 * 换了一层时新的一层怎么进来，正文与动作行各挂一份、同起同停：按 stepPane 从来向一侧 16 px 处滑入并淡入，旧的一层同帧撤掉、不交叉。
 * 减少动画时只淡入。来向为 0 时直接是成品。
 */
function layerMotion(dir: LayerDir, reduced: boolean) {
  return { variants: reduced ? stepPaneFade : stepPane, custom: dir, initial: dir === 0 ? false : "enter", animate: "center" } as const;
}

type LayerMotion = ReturnType<typeof layerMotion>;

/** 槽位上的任务图标名来自引擎；图标表里没有的名字是接线错误，直接抛出。 */
function leadIcon(name: string): IconName {
  if (!(name in ICON_PATHS)) throw new Error(`状态岛的图标名不在图标表里：${name}`);
  return name as IconName;
}

/**
 * 一面的百分数按那一局或那个任务此刻的真实进度写（启动封顶 99%，与列表行同一口径）；只有启动与任务面有百分数。
 * 视图比会话与任务晚一次提交，那一拍里面上的会话或任务可能已经不在，这时不写百分数。
 */
function livePercent(face: Face, sessions: readonly SessionState[], tasks: readonly Task[]): string | null {
  if (face.kind === "launch") {
    const session = sessions.find((s) => s.taskId === face.sessionId);
    return session === undefined ? null : percent(session.progress, true);
  }
  if (face.kind === "task") {
    const task = tasks.find((t) => t.id === face.taskId);
    return task === undefined ? null : percent(task.progress);
  }
  return null;
}

function Island({ sessions, tasks, instances }: { sessions: readonly SessionState[]; tasks: readonly Task[]; instances: readonly InstanceSummary[] }) {
  const actions = useLauncherActions();
  const host = useLaunchHost();
  const catalog = useBlockCatalog();
  const { tier } = useShell();
  const reduced = useReducedMotionConfig() === true;
  const [open, setOpen] = useState(false);
  // 「正在结束」是纯界面态，按会话 id 记：确认结束或点了取消、IPC 还没返回的这段时间；超时由动作本身以错误结束
  const [stopping, setStopping] = useState<ReadonlySet<string>>(() => new Set());
  // 实例可能先于会话消失（刚被删除，会话还在退场）：查不到实例时退回 id 显示
  const nameOf = useCallback(
    (id: string) => {
      const found = instances.find((i) => i.id === id);
      return found === undefined ? id : found.name;
    },
    [instances],
  );
  const source = useMemo(() => ({ sessions, tasks, instanceName: nameOf, stopping }), [sessions, tasks, nameOf, stopping]);
  const { clock: islandClock, engine, view } = useIslandEngine(source);
  const main = view.main;
  const swapFocus = useRef<SwapFocus | null>(null);
  const close = useCallback(() => {
    swapFocus.current = null;
    setOpen(false);
  }, []);
  const onOpenChange = useCallback((next: boolean) => {
    if (!next) swapFocus.current = null;
    setOpen(next);
  }, []);
  const activeTasks = tasks.filter((t) => t.status === "running").length;
  // 既没有会话、也没有进行中的任务时面板跟着关上，不留一个空的面板开着。按此刻的数据定、不等视图：视图晚一拍，
  // 等它的话会话清空的那次渲染里正文先变空、下一拍面板才开始收；同一次渲染里就关，承载组件才留得住关闭前最后一次的正文
  const hasContent = sessions.length > 0 || activeTasks > 0;
  if (open && !hasContent) {
    swapFocus.current = null;
    setOpen(false);
  }
  // 面板只有一行且是会话时直接是它的详情；多于一行、或唯一的一行是任务时先是列表，点了哪一行才是哪一局。
  // 按此刻的会话与任务算（面板里每个会话一行、每个进行中的任务一行），不按视图：视图在提交后的微任务里才跟上，
  // 失败后重新启动（同一实例换了新的会话 id）的那次提交里按旧 id 找不到会话，详情会翻成列表、下一拍又翻回来
  const soleSession = sessions.length === 1 && activeTasks === 0 ? sessions[0] : null;
  const listFirst = soleSession === null;
  // 那一局被收起或停留到点拿掉了就回到列表。面板关上即忘掉选过哪一局
  const [picked, setPicked] = useState<string | null>(null);
  const pickedSession = useLauncherSelector((s) => (picked === null ? null : sessionById(s, picked)), sameSessionExceptLogs);
  if (picked !== null && (!open || pickedSession === null)) {
    // 面板开着、退回的是列表时，焦点原在那一局的详情里（多半是刚点的「收起」），跟着落到列表里，不掉回页面
    if (open && listFirst) swapFocus.current = { to: "first" };
    setPicked(null);
  }
  const shown = listFirst ? pickedSession : soleSession;
  const shownInstance = shown === null ? undefined : instances.find((i) => i.id === shown.instanceId);
  // 详情里画的那一局；为 null 时详情是列表
  const detail = shown === null ? null : { session: shown, instance: shownInstance, name: instanceName(shown, shownInstance) };
  // 计时只在有运行中的局要画时走：主岛是在玩的一局（点击区的读屏名称带时长），或面板开着、里面有运行中的
  const anyRunning = sessions.some((x) => x.phase === "running");
  const now = useRunningNow(anyRunning && (open || (main !== null && main.kind === "game")));
  // 进度环推满那一拍与列表里加载那一行的百分数按 focusSession 选出的那一局（加载中的优先）算；收起态由定级引擎决定，与它无关
  const focus = useLauncherSelector(focusSession, sameSessionExceptLogs);
  const loading = focus !== null && isLoadingPhase(focus.phase);
  // 这座岛上画过加载的那一局。它进入运行时详情里的进度环先推满、留一拍再退场
  const [loadedTask, setLoadedTask] = useState(loading ? focus.taskId : null);
  if (loading && loadedTask !== focus.taskId) setLoadedTask(focus.taskId);
  const finished = useFinishing(focus === null ? [] : loadingFinished(focus, loadedTask), useCompletionHold());
  const finishing = focus !== null && finished.has(focus.taskId);
  const progressShown = loading || finishing;
  // 列表里加载那一行的百分数读这条平滑。没有会话时它不被任何地方读，钩子不能按条件调用，所以停在 0
  const smoothProgress = useIslandProgress(focus === null ? 0 : focus.progress, focus === null ? "" : focus.taskId);
  // 详情在加载期间开着：加载结束（进入运行、失败、取消）后阶段清单留到面板关闭，停在最终状态。按会话 id 记留的是哪一局的，
  // 换看另一局时不沿用。清单连间距两百多像素，加载一结束就抽走会让日志与动作行上跳、面板底边骤缩；关掉再打开时不在加载期就不画
  const shownLoading = shown !== null && isLoadingPhase(shown.phase);
  const [stagesFor, setStagesFor] = useState<string | null>(null);
  if (open && shown !== null && shownLoading && stagesFor !== shown.taskId) setStagesFor(shown.taskId);
  if (!open && stagesFor !== null) setStagesFor(null);
  const stages = shown !== null && (shownLoading || stagesFor === shown.taskId);
  // 列表与单局详情互换时的来向：渲染时就定下，新的一层挂上的那次提交按它起步。面板关着时归零，下次打开的第一层不滑
  const layerView: DetailView = detail === null ? "list" : "detail";
  const [layer, setLayer] = useState<{ view: DetailView; dir: LayerDir }>({ view: layerView, dir: 0 });
  if (layer.view !== layerView || (!open && layer.dir !== 0)) setLayer({ view: layerView, dir: !open ? 0 : layerView === "detail" ? 1 : -1 });
  const layerIn = layerMotion(layer.dir, reduced);
  // 清单出没时被挤开的日志区沿 morph 让位，与面板外壳的形变同一刻起步
  const detailReflow = useReflow<HTMLDivElement>("morph");
  // 点击区的读屏名称：主岛那一面的名字、状态与数字。百分数读那一局或那个任务此刻的真实进度：
  // 面上的 percent() 是引擎里平滑中的值，这里只在重渲染时取一次，启动刚开始时会一直停在 0%
  const mainSecond = main === null ? "" : [main.label, livePercent(main, sessions, tasks), main.clock()].filter((part): part is string => part !== null).join(" ");
  // 面板里除这一面对应的会话外的会话行数，按此刻的会话算：面上的 more 只数同组的，崩溃或失败的一局降为「刚刚」后就不再算进去。
  // 下载任务不算，名称里说的是「另有几个游戏会话」
  const otherSessions = main === null ? 0 : sessions.filter((s) => s.taskId !== main.sessionId).length;
  const label = main === null ? ISLAND_COPY.listLabel : otherSessions > 0 ? ISLAND_COPY.labelWithOthers(main.title, mainSecond, otherSessions) : ISLAND_COPY.label(main.title, mainSecond);
  // 实时播报只播主岛那一局的阶段变化；主岛是任务或没有东西时不播
  const mainSession = main === null || main.sessionId === null ? undefined : sessions.find((s) => s.taskId === main.sessionId);
  const renderLead = (slot: LeadSlot) => {
    if (slot.inst !== null) {
      const inst = instances.find((i) => i.id === slot.inst?.id);
      return inst === undefined ? null : <InstanceBlock instanceId={inst.id} cover={instanceCover(inst, catalog)} width={22} />;
    }
    if (slot.icon !== null) return <Icon name={leadIcon(slot.icon)} size={20} />;
    return null;
  };

  const endSession = async (taskId: string) => {
    setStopping((cur) => new Set(cur).add(taskId));
    await host.run(() => actions.stop(taskId), ACTION_ERROR.stop);
    setStopping((cur) => {
      const next = new Set(cur);
      next.delete(taskId);
      return next;
    });
  };
  const controlsFor = (target: SessionState, targetName: string): IslandControls => ({
    stopping: stopping.has(target.taskId),
    cancel: () => void endSession(target.taskId),
    stop: () =>
      void (async () => {
        if (await host.confirm({ ...CONFIRM_COPY.stopGame(targetName), tone: "danger" })) await endSession(target.taskId);
      })(),
    dismiss: () => actions.dismissSession(target.taskId),
    openLogs: () => host.go({ page: "instance", id: target.instanceId, tab: "logs" }),
    openCrash: () => host.go({ page: "instance", id: target.instanceId, tab: "crash" }),
    fix: (kind) =>
      void host.run(async () => {
        const fix = actions.failureFix(target.taskId, kind);
        if ("to" in fix) host.go(fix.to);
        else await host.run(fix.run, fix.errorTitle);
      }, ACTION_ERROR.launch(targetName)),
  });
  const pick = (taskId: string) => {
    swapFocus.current = { to: "back" };
    setPicked(taskId);
  };
  const back = () => {
    if (picked !== null) swapFocus.current = { to: "row", taskId: picked };
    setPicked(null);
  };
  /** 互换后的那次提交里，要的那个按钮挂上时把焦点给它，只给一次。 */
  const focusOnSwap = (wanted: (want: SwapFocus) => boolean) => (el: HTMLButtonElement | null) => {
    const want = swapFocus.current;
    if (el === null || want === null || !wanted(want)) return;
    swapFocus.current = null;
    el.focus();
  };

  return (
    <>
      <IslandOutline
        clock={islandClock}
        engine={engine}
        tier={tier}
        label={label}
        panelLabel={detail === null ? islandListLabel(sessions.length) : ISLAND_COPY.detailsLabel(detail.name)}
        open={open && hasContent}
        onOpenChange={onOpenChange}
        renderLead={renderLead}
      >
        {/* 列表与单局详情各是一层，按 layerView 换节点：新的一层从来向一侧滑入，旧的一层同帧撤掉 */}
        <motion.div key={layerView} ref={detailReflow} className={styles.detail} {...layerIn}>
          {detail === null ? (
            <SessionList
              rows={view.panel}
              now={now}
              stopping={stopping}
              controlsFor={controlsFor}
              onPick={pick}
              onClose={close}
              focusRow={(taskId) => focusOnSwap((want) => want.to === "first" || (want.to === "row" && want.taskId === taskId))}
              loading={loading ? { taskId: focus.taskId, progress: smoothProgress } : null}
            />
          ) : (
            <>
              {/* 不再先显示列表时它随之退场（淡出并脱离布局），下面的内容由正文的让位接住 */}
              <Appear itemClassName={styles.back}>
                {listFirst && (
                  <Button key="back" ref={focusOnSwap((want) => want.to === "back")} variant="ghost" size="sm" icon="chevron-left" onClick={back}>
                    {ISLAND_COPY.backToList}
                  </Button>
                )}
              </Appear>
              {/* 加载过的那一局才有推满的那一拍；别的局只在加载中画环（同一时刻只有一局在加载，它就是 focus 那一局） */}
              <DetailHead
                session={detail.session}
                instance={detail.instance}
                name={detail.name}
                now={now}
                ring={focus !== null && detail.session.taskId === focus.taskId ? progressShown : isLoadingPhase(detail.session.phase)}
              />
              {/* 换了一次启动（taskId 变）时清单重新挂载，勾号按新的这次启动算 */}
              <Appear>{stages && <StageList key={detail.session.taskId} session={detail.session} />}</Appear>
              <LatestLogs sessionId={detail.session.taskId} />
            </>
          )}
        </motion.div>
        {detail !== null && <DetailActions session={detail.session} controls={controlsFor(detail.session, detail.name)} onClose={close} layerIn={layerIn} />}
      </IslandOutline>
      <span className="sk-sr-only" aria-live="polite">
        {mainSession === undefined ? null : ISLAND_COPY.announce(nameOf(mainSession.instanceId), sessionPhaseLabel(mainSession))}
      </span>
    </>
  );
}

/** 显示用的会话：下载中的速度换成平滑过的那个；别的不动。 */
function withShownSpeed(session: SessionState, speedBps: number): SessionState {
  const d = session.download;
  if (session.phase !== "downloading" || d === null || d.speedBps === speedBps) return session;
  return { ...session, download: { ...d, speedBps } };
}

/**
 * 写速度的那几行字用的会话：下载速度平滑过、每秒最多换两次字。只在下载阶段喂真实速度：别的阶段没有数据在流，下载记录里留着的是最后一次的速度。
 * 节拍放在只画这一行字的小段里（与下载任务页的 TaskMeta 同一做法）：到点补字时只重画这一行，状态岛与详情的其余部分不跟着重渲染，
 * 详情收起时也就没有节拍。详情头与下载那一行各取一份：喂的是同一串速度，下载阶段之外都喂 0，进下载时同一刻从头起步
 * （在下载中打开详情时两份也是同一次挂载），写出来是同一个数。代价是在下载中途打开详情时，第一拍写的是此刻的速度，之后才接着平滑。
 */
function useShownSpeedSession(session: SessionState): SessionState {
  const speed = useDisplaySpeed(session.phase === "downloading" && session.download !== null ? session.download.speedBps : 0);
  return withShownSpeed(session, speed);
}

/**
 * 加载刚走完的那一局：交给 useFinishing 的完成项，运行起点就是加载结束的时刻。只认进入运行的、且在这座岛上画过加载的那一局
 * （loadedTask）：找回的一局一来就在运行，没有进度条可推满；失败与取消没有走满这回事。
 */
export function loadingFinished(session: SessionState, loadedTask: string | null): FinishedItem[] {
  if (session.phase !== "running" || session.taskId !== loadedTask) return [];
  if (session.runningSince === null) throw new Error("running 会话缺少运行起点");
  return [{ id: session.taskId, finishedAt: session.runningSince }];
}

/**
 * 状态岛的进度：列表里加载那一行的百分数读这条平滑。字从 0% 起、照真实进度写，不带最少显示长度；
 * 换一局（track 变）时直接跳到新一局的进度，不从上一局停下的位置往回走。
 */
export function useIslandProgress(progress: number, track: string): MotionValue<number> {
  return useSmoothProgress(progress, track).smooth;
}

/** ring：进度环在不在。加载中，以及加载刚走完、环正推到满格的那一拍（这时已在运行，按 100% 算，不再封顶 99%）。 */
function DetailHead({ session, instance, name, now, ring }: { session: SessionState; instance: InstanceSummary | undefined; name: string; now: number; ring: boolean }) {
  const catalog = useBlockCatalog();
  const loading = isLoadingPhase(session.phase);
  return (
    <div className={styles.head}>
      <span className={styles.headBlock} aria-hidden="true">
        {instance !== undefined && <InstanceBlock instanceId={instance.id} cover={instanceCover(instance, catalog)} width={28} />}
      </span>
      <div className={styles.headText}>
        <p className={styles.headName}>{name}</p>
        <HeadPhase session={session} now={now} />
      </div>
      {/* 进度环比头部文字两行矮，撤掉不改头部高度；加载结束时淡出而不是瞬没 */}
      <Appear itemClassName={styles.headRing}>
        {ring && <ProgressRing key="ring" value={session.progress} size={36} capAt99={loading} track={session.taskId} label={ISLAND_COPY.progressLabel} />}
      </Appear>
    </div>
  );
}

/** 详情头的副行：阶段，加上下载进度与速度、计时这类说明。 */
function HeadPhase({ session, now }: { session: SessionState; now: number }) {
  const shown = useShownSpeedSession(session);
  const detail = sessionDetail(shown, now);
  const phase = sessionPhaseLabel(shown);
  return (
    <p className={styles.headPhase} data-reason={shown.phase === "failed" || shown.phase === "crashed" || undefined}>
      {detail === null ? phase : `${phase} · ${detail}`}
    </p>
  );
}

/** halted：加载已经结束（失败或取消）时停下的那一步，外观同未开始，不再画成进行中。 */
export type StageState = "done" | "now" | "todo" | "halted";

/** 阶段清单不含最后一项「游戏运行中」：清单只列加载的各步，加载结束后留在开着的详情里也只是停在最终状态。 */
const LOADING_STAGES = LAUNCH_STAGES.slice(0, -1);

/** loading 为 false 时清单是加载结束后留在详情里的：头部已写着「启动失败」「已取消」，出事那一步不能还像在进行。 */
export function stageState(stageIndex: number, index: number, loading: boolean): StageState {
  if (index < stageIndex) return "done";
  if (index > stageIndex) return "todo";
  return loading ? "now" : "halted";
}

/**
 * 下载阶段那一行的右侧：进行中写「done/total · 速度」，没有缺失文件时写「无需下载」。
 * 没有缺失文件时后端在这一步推一份 total 为 0 的进度，而要下的一批是空的时不推进度，所以 total 为 0 只表示整步无需下载。
 * 加载在这一步就结束了（取消、失败）时只写 done/total：那一行已停成 halted，头部写着「已取消」「启动失败」，再写速度就像还在下载。
 */
export function downloadStageNote(session: SessionState): string | null {
  const d = session.download;
  const nothing = d !== null && d.total === 0;
  if (session.stageIndex === DOWNLOAD_STAGE) {
    if (nothing) return SESSION_COPY.noDownload;
    if (d === null || d.total === null) return null;
    const files = `${d.done}/${d.total}`;
    return isLoadingPhase(session.phase) ? `${files} · ${formatSpeed(d.speedBps)}` : files;
  }
  if (session.stageIndex > DOWNLOAD_STAGE && (d === null || nothing)) return SESSION_COPY.noDownload;
  return null;
}

/**
 * 阶段清单一行的右侧：下载阶段写进度或「无需下载」；其余情况下这一阶段有启动器提醒（例如准备阶段检查项给出的警告）
 * 时写「N 条提醒」。提醒只记在日志里、不弹通知，这里是它在界面上唯一的痕迹。
 */
export function stageNote(session: SessionState, index: number): string | null {
  if (index === DOWNLOAD_STAGE) {
    const note = downloadStageNote(session);
    if (note !== null) return note;
  }
  const warned = session.stageWarnings[index];
  if (warned === undefined) throw new Error(`启动阶段 ${index} 没有提醒计数`);
  return warned > 0 ? ISLAND_COPY.stageWarnings(warned) : null;
}

function StageList({ session }: { session: SessionState }) {
  // 打开详情时已经完成的阶段直接画勾；之后才完成的那一步才弹出并淡入，否则每次打开都像所有阶段刚刚完成
  const [doneBeforeOpen] = useState(session.stageIndex);
  const loading = isLoadingPhase(session.phase);
  // 勾号换上空圈的那一格：与换一枚小控件同一口径，从 0.6 走 pop 弹出；减少动画时只淡入
  const check = useReducedMotionConfig() === true ? faceSwap.reduced : faceSwap.pop;
  return (
    <ol className={styles.stages} aria-label={ISLAND_COPY.stagesLabel}>
      {LOADING_STAGES.map((label, i) => {
        const st = stageState(session.stageIndex, i, loading);
        return (
          <li key={label} className={styles.stage} data-state={st}>
            <span className={styles.stageDot} aria-hidden="true">
              {st === "done" && (
                <motion.span className={styles.stageCheck} initial={i < doneBeforeOpen ? false : check.initial} animate={check.animate}>
                  <Icon name="check" size={12} />
                </motion.span>
              )}
            </span>
            <span className={styles.stageLabel}>{label}</span>
            {i === DOWNLOAD_STAGE ? <DownloadStageNote session={session} /> : <StageNoteText note={stageNote(session, i)} />}
          </li>
        );
      })}
    </ol>
  );
}

function StageNoteText({ note }: { note: string | null }) {
  return note === null ? null : <span className={styles.stageNote}>{note}</span>;
}

/** 下载那一行的右侧：写着速度，换字节拍在这一小段里，补字时清单的其余各行不跟着重渲染。 */
function DownloadStageNote({ session }: { session: SessionState }) {
  const shown = useShownSpeedSession(session);
  return <StageNoteText note={stageNote(shown, DOWNLOAD_STAGE)} />;
}

/** 详情里日志区的行数；样式里日志区的固定高度按它算。 */
export const LOG_LINES = 4;

/**
 * 详情里最近的几行日志：整座状态岛只有它订阅日志，详情收起时它不挂载。
 * 日志区常驻、高度固定为 LOG_LINES 行：首批日志常晚于详情打开才到、前几行逐批补齐，块要是随行数长高，下面的动作行会被一次次往下推。
 * 这一局已从列表里拿掉（退场动画期间）时选择器拿不到日志：照旧画最后见过的几行，淡出途中内容不突然变空。
 */
function LatestLogs({ sessionId }: { sessionId: string }) {
  const live = useLauncherSelector((s) => {
    const session = sessionById(s, sessionId);
    return session === null ? null : session.logs;
  });
  const seen = useRef<SessionState["logs"]>([]);
  if (live !== null) seen.current = live;
  const logs = seen.current;
  const lines = logs.slice(-LOG_LINES);
  const offset = logs.length - lines.length;
  return (
    <div className={styles.logs} role="log" aria-label={ISLAND_COPY.logLabel}>
      {lines.map((line, i) => (
        <p key={offset + i} className={styles.logLine} data-level={line.level}>
          {`${clock(line.at)} ${line.text}`}
        </p>
      ))}
    </div>
  );
}

interface IslandControls {
  stopping: boolean;
  cancel(): void;
  stop(): void;
  dismiss(): void;
  openLogs(): void;
  openCrash(): void;
  fix(kind: FailureFixKind): void;
}

function islandFailure(session: SessionState) {
  if (session.failure === null) throw new Error("failed 会话缺少失败码");
  return failureCopy(session.failure.code, session.failure.params, { accountName: session.accountName, accountKind: session.accountKind, javaPinned: false });
}

/** 结束这一局的按钮：加载中是「取消启动」，运行中是「结束游戏」。 */
type EndAction = "cancel" | "stop";

function liveEndAction(phase: SessionState["phase"]): EndAction | null {
  if (isLoadingPhase(phase)) return "cancel";
  return phase === "running" ? "stop" : null;
}

/** 正在加载的那一局与它的那条平滑进度（useIslandProgress）：列表里那一行的百分数直接读它。 */
interface LoadingProgress {
  taskId: string;
  progress: MotionValue<number>;
}

/** 列表的读屏名称：面板里只有下载任务时不能念「游戏会话」，改用任务的叫法，与列表标题（listTitle、taskListTitle）同一个分法。 */
export function islandListLabel(sessionCount: number): string {
  return sessionCount > 0 ? ISLAND_COPY.listLabel : ISLAND_COPY.taskListLabel;
}

/**
 * 详情里的列表：按视图里面板的行排，各局与下载任务混在一起，崩溃、启动失败降级成「刚刚」的那几行在最后，前面带一个小标题。
 * 会话一行是实例名与阶段（运行中写已运行时长），点它进入那一局的详情，行尾是这一局的动作；任务一行点了去下载任务页。
 * 列表只在详情开着、且画列表时挂载，按各局除日志以外的字段订阅。
 * 列表挂上时就在的行跟着这一层出现；之后来的行淡入并从略小处落到位，走掉的行留在流里淡出（不进 popLayout：抽出流外的末行
 * 会挂在已经收上去的下沿之外），播完才离开布局，这时下面的行沿 morph 滑上来，与外框下沿同起同停。
 */
function SessionList({
  rows,
  now,
  stopping,
  controlsFor,
  onPick,
  onClose,
  focusRow,
  loading,
}: {
  /** 面板的行，已按级别排好。行对象上的函数是现读的，不能拷贝。 */
  rows: readonly Row[];
  now: number;
  stopping: ReadonlySet<string>;
  controlsFor: (session: SessionState, name: string) => IslandControls;
  onPick: (taskId: string) => void;
  /** 关掉面板：任务行去下载任务页之前先关。 */
  onClose: () => void;
  focusRow: (taskId: string) => (el: HTMLButtonElement | null) => void;
  loading: LoadingProgress | null;
}) {
  const sessions = useLauncherSelector((s) => s.sessions, sameSessionsExceptLogs);
  const mounted = useMounted();
  const list = useReflow<HTMLUListElement>("morph");
  const byId = new Map(sessions.map((s) => [s.taskId, s]));
  // 视图比会话晚一次提交：那一拍里行上的会话可能已经拿掉（这一行照拿掉处理、播退场），新会话也还没有行（下一拍才进来）。
  // 先筛掉画不了的行再找「刚刚」从哪一行起，小标题不单独留在一组空行前面
  const drawn = rows.filter((row) => row.sessionId === null || byId.has(row.sessionId));
  const firstRecent = drawn.findIndex((row) => row.section === "recent");
  return (
    <>
      {/* 只有下载任务时不能写「0 个游戏会话」：改用任务的叫法 */}
      <p className={styles.listTitle}>{sessions.length > 0 ? ISLAND_COPY.listTitle(sessions.length) : ISLAND_COPY.taskListTitle(rows.filter((row) => row.sessionId === null).length)}</p>
      <ul ref={list} className={styles.sessions} aria-label={islandListLabel(sessions.length)}>
        <AnimatePresence>
          {drawn.flatMap((row, i) => {
            const items = i === firstRecent ? [<GroupTitle key="title:recent" enter={mounted.current} text={ISLAND_COPY.recentTitle} />] : [];
            if (row.sessionId !== null) {
              const s = byId.get(row.sessionId);
              if (s === undefined) throw new Error(`面板行 ${row.key} 的会话已筛过却查不到`);
              items.push(
                <SessionRow
                  key={s.taskId}
                  enter={mounted.current}
                  session={s}
                  now={now}
                  stopping={stopping.has(s.taskId)}
                  controlsFor={controlsFor}
                  onPick={onPick}
                  openRef={focusRow(s.taskId)}
                  progress={loading !== null && loading.taskId === s.taskId ? loading.progress : null}
                />,
              );
              return items;
            }
            if (row.taskId === null) throw new Error(`面板行 ${row.key} 既不对应会话也不对应任务`);
            items.push(<TaskRow key={`task:${row.taskId}`} enter={mounted.current} row={row} onClose={onClose} />);
            return items;
          })}
        </AnimatePresence>
      </ul>
    </>
  );
}

/** 列表里一组的小标题；进出场与行同一套，所以也是 li。 */
function GroupTitle({ enter, text }: { enter: boolean; text: string }) {
  const insert = useInsertItem();
  const [entering] = useState(enter);
  const painted = usePaintedOnce("row", entering);
  return (
    <motion.li
      className={styles.groupTitle}
      role="presentation"
      initial={entering ? insert.initial : false}
      animate={painted ? insert.animate : insert.initial}
      exit={insert.exit}
    >
      {text}
    </motion.li>
  );
}

/** 任务行的百分比与进度条读的是引擎里平滑过的现读值；一秒刷几次就够，不逐帧重渲染。 */
const TASK_ROW_REFRESH_MS = 250;

function taskIcon(row: Row): IconName {
  const icon = row.icon;
  if (icon === null || !(icon in ICON_PATHS)) throw new Error(`任务行 ${row.key} 的图标不可用：${String(icon)}`);
  return icon as IconName;
}

/**
 * 列表里的一个下载任务：图标、标题与状态、行尾百分比，底部一条细进度条。整行是一个按钮，点了关掉面板去下载任务页。
 * 进度未知时不写百分比，进度条只留底槽。
 */
function TaskRow({ enter, row, onClose }: { enter: boolean; row: Row; onClose: () => void }) {
  const { go } = useNav();
  const insert = useInsertItem();
  const [entering] = useState(enter);
  const painted = usePaintedOnce("row", entering);
  const present = useIsPresent();
  const [, refresh] = useReducer((n: number) => n + 1, 0);
  useEffect(() => {
    const id = window.setInterval(refresh, TASK_ROW_REFRESH_MS);
    return () => window.clearInterval(id);
  }, []);
  const pct = row.percent();
  const progress = row.progress();
  const label = row.label;
  return (
    <motion.li
      className={styles.task}
      data-state={row.state}
      inert={!present}
      initial={entering ? insert.initial : false}
      animate={painted ? insert.animate : insert.initial}
      exit={insert.exit}
    >
      <button
        type="button"
        className={styles.taskOpen}
        aria-label={ISLAND_COPY.taskRowLabel(row.title, pct === null ? label : `${label} ${pct}`)}
        onClick={() => {
          onClose();
          go({ page: "tasks" });
        }}
      >
        <span className={styles.taskIcon} aria-hidden="true">
          <Icon name={taskIcon(row)} size={16} />
        </span>
        <span className={styles.sessionText}>
          <span className={styles.sessionName}>{row.title}</span>
          <span className={styles.taskLabel}>{label}</span>
        </span>
        {pct !== null && <span className={styles.taskPercent}>{pct}</span>}
        <span className={styles.taskTrack} aria-hidden="true">
          {progress !== null && <span className={styles.taskFill} style={{ transform: `scaleX(${progress})` }} />}
        </span>
      </button>
    </motion.li>
  );
}

/**
 * 列表一行的阶段文字，写法见 islandSecond。加载中的那一行（同一时刻只有一局在加载，它就是 focusSession 那一局）的百分数
 * 读那一局的平滑进度，在行内原地走，不随每次进度推送整行重写。
 */
function RowPhaseText({ second, progress }: { second: IslandSecond; progress: MotionValue<number> | null }) {
  if (progress === null || second.value === null) return islandSecondText(second);
  return (
    <>
      {second.label !== null && `${second.label} `}
      <PercentOf value={progress} />
    </>
  );
}

function SessionRow({
  enter,
  session,
  now,
  stopping,
  controlsFor,
  onPick,
  openRef,
  progress,
}: {
  /** 列表挂上之后才来的行：播入场。 */
  enter: boolean;
  session: SessionState;
  now: number;
  stopping: boolean;
  controlsFor: (session: SessionState, name: string) => IslandControls;
  onPick: (taskId: string) => void;
  openRef: (el: HTMLButtonElement | null) => void;
  progress: MotionValue<number> | null;
}) {
  const instance = useLauncherSelector((s) => findInstance(s, session.instanceId));
  const catalog = useBlockCatalog();
  const reduced = useReducedMotionConfig() === true;
  // ul 的直接子项只能是 li，不能再包一层 Appear；减少动画时进出只留透明度
  const insert = useInsertItem();
  // 冻结挂载那一刻的值：列表挂上之后每次渲染给的都为真，已经显示着的行不能因此退回起点
  const [entering] = useState(enter);
  const painted = usePaintedOnce("row", entering);
  // 退场时行留在流里淡出、播完才移除：这段时间带 inert，行里的按钮点不到、聚焦不到，读屏也不再读它
  const present = useIsPresent();
  const name = instanceName(session, instance);
  const second = islandSecond(session, now, stopping);
  const controls = controlsFor(session, name);
  // 行尾的结束按钮与详情动作行同一规矩：结束后留在原位改为不可用，直到这一行随会话拿掉；留的是此前显示的那一个。
  // 换成别的按钮的话，刚确认过「结束游戏」、焦点正停在它上面时按钮被抽走，焦点掉回页面
  const live = liveEndAction(session.phase);
  const [shownEnd, setShownEnd] = useState(live);
  if (live !== null && live !== shownEnd) setShownEnd(live);
  const end = live !== null ? live : session.phase === "stopped" ? shownEnd : null;
  const ended = session.phase === "failed" || session.phase === "crashed";
  return (
    <motion.li
      className={styles.session}
      data-tone={islandTone(session)}
      inert={!present}
      initial={entering ? insert.initial : false}
      animate={painted ? insert.animate : insert.initial}
      exit={insert.exit}
    >
      <button ref={openRef} type="button" className={styles.sessionOpen} aria-label={ISLAND_COPY.label(name, islandSecondText(second))} onClick={() => onPick(session.taskId)}>
        <span className={styles.blockFrame} aria-hidden="true">
          {instance !== undefined && <InstanceBlock instanceId={instance.id} cover={instanceCover(instance, catalog)} width={20} />}
        </span>
        <span className={styles.sessionText}>
          <span className={styles.sessionName}>{name}</span>
          {/* 阶段文字一变整行换掉（lineSwap）；百分比与计时在行内原地走。新旧两行叠在同一格里交接 */}
          <span className={styles.sessionPhase}>
            <AnimatePresence initial={false}>
              <motion.span
                key={second.label === null ? "value-only" : `label:${second.label}`}
                className={styles.sessionFace}
                variants={reduced ? lineSwapFade : lineSwap}
                initial="enter"
                animate="show"
                exit="leave"
              >
                <RowPhaseText second={second} progress={progress} />
              </motion.span>
            </AnimatePresence>
          </span>
        </span>
      </button>
      {/* 行尾换一个按钮（加载转运行、失败、崩溃）时新旧两个在原处交叉淡化，旧的脱离布局 */}
      <Appear itemClassName={styles.rowAction}>
        {end === "cancel" && (
          <Button
            key="cancel"
            variant="secondary"
            size="sm"
            icon="x"
            loading={live === "cancel" && stopping}
            disabled={live !== "cancel"}
            focusableWhenDisabled
            aria-label={ISLAND_COPY.rowAction(LAUNCH_COPY.cancel, name)}
            onClick={controls.cancel}
          >
            {LAUNCH_COPY.cancel}
          </Button>
        )}
        {end === "stop" && (
          <Button
            key="stop"
            variant="secondary"
            size="sm"
            icon="stop"
            loading={live === "stop" && stopping}
            disabled={live !== "stop"}
            focusableWhenDisabled
            aria-label={ISLAND_COPY.rowAction(LAUNCH_COPY.stopGame, name)}
            onClick={controls.stop}
          >
            {LAUNCH_COPY.stopGame}
          </Button>
        )}
        {ended && (
          <Button key="dismiss" variant="ghost" size="sm" aria-label={ISLAND_COPY.rowAction(LAUNCH_COPY.dismiss, name)} onClick={controls.dismiss}>
            {LAUNCH_COPY.dismiss}
          </Button>
        )}
      </Appear>
    </motion.li>
  );
}

/** 动作行里一项的布局矩形（px），相对动作行，不含 transform 与 translate。 */
interface ActionBox {
  left: number;
  top: number;
  width: number;
  height: number;
}

/** 让位交给 Web Animations 的一段位移：box 是这一项终点处的布局矩形，keys 是各关键帧距起步的毫秒数与那一刻的 translate。 */
interface ActionPassage {
  box: ActionBox;
  start: number;
  keys: readonly { at: number; x: number; y: number }[];
}

/** 两个矩形有没有叠在一起；只贴着边不算。 */
function overlaps(a: ActionBox, b: ActionBox): boolean {
  return a.left < b.left + b.width && b.left < a.left + a.width && a.top < b.top + b.height && b.top < a.top + a.height;
}

/**
 * passages 里的兄弟途经 target 时，最后一次压在它上面之后的那个关键帧的时刻（文档时间轴）；都没压上时为 null。
 * 关键帧之间线性相连，相邻两帧只隔 1/120 秒（lib/slide），按关键帧比就够；取压着的最后一帧的下一帧，宁晚不早。
 */
function passedAt(target: ActionBox, passages: readonly ActionPassage[]): number | null {
  let clear: number | null = null;
  for (const { box, start, keys } of passages) {
    for (let i = keys.length - 1; i >= 0; i--) {
      const { x, y } = keys[i];
      if (!overlaps({ ...box, left: box.left + x, top: box.top + y }, target)) continue;
      const at = start + keys[Math.min(i + 1, keys.length - 1)].at;
      if (clear === null || at > clear) clear = at;
      break;
    }
  }
  return clear;
}

/** 这一项的布局矩形：动作行是定位祖先，量到的就是相对它的位置。 */
function actionBox(el: HTMLElement): ActionBox {
  return { left: el.offsetLeft, top: el.offsetTop, width: el.offsetWidth, height: el.offsetHeight };
}

/** 关键帧里的 translate；只写了一个值时纵向是 0（CSS 的 translate 就是这么解释的）。 */
function translateOf(value: string): { x: number; y: number } {
  const [x, y = "0px"] = value.trim().split(/\s+/);
  const parsed = { x: parseFloat(x), y: parseFloat(y) };
  if (!Number.isFinite(parsed.x) || !Number.isFinite(parsed.y)) throw new Error(`读不懂让位关键帧的 translate：${value}`);
  return parsed;
}

/** 让位此刻挂在这一项上的那一段；没有、或起步时刻还没定（不是走 morph 的让位）时为 null。 */
function passageOf(el: HTMLElement): ActionPassage | null {
  for (const animation of el.getAnimations()) {
    const effect = animation.effect;
    const start = animation.startTime;
    if (!(effect instanceof KeyframeEffect) || typeof start !== "number") continue;
    const frames = effect.getKeyframes();
    if (frames.length < 2 || !frames.every((frame) => typeof frame.translate === "string")) continue;
    const duration = effect.getTiming().duration;
    if (typeof duration !== "number") throw new Error(`让位的时长应是毫秒数，实为 ${String(duration)}`);
    return { box: actionBox(el), start, keys: frames.map((frame) => ({ at: frame.computedOffset * duration, ...translateOf(String(frame.translate)) })) };
  }
  return null;
}

function buttonIn(item: HTMLElement): HTMLButtonElement {
  const button = item.querySelector("button");
  if (button === null) throw new Error("动作行里的一项没有按钮");
  return button;
}

/**
 * 原地退场的这一项压着新按钮：它的按钮自己先淡到全透明并停在那里，返回淡完的时刻（文档时间轴）。之前已经挂过的沿用那一段。
 * 外面那层（Appear）的退场由 framer-motion 起步，起点随提交到下一帧隔多久而定（不超过 40 ms 取提交那一刻，超过取那一帧），
 * 淡完的时刻在这里拿不准；按钮上这一段淡完的时刻是定的，新按钮按它起步就不会与它叠着画。
 * 起点钉在提交后的第一帧动笔的那一刻（now）：钉在提交那一刻的话，那一帧来得晚时第一帧画出来已淡掉大半，甚至直接没了。
 * 用 fade.quick：先出后入，新按钮少等一些。
 */
function vacate(item: HTMLElement, now: number, vacating: WeakMap<Element, Animation>): number {
  let away = vacating.get(item);
  if (away === undefined) {
    away = playTween(buttonIn(item), [{}, { opacity: 0 }], fade.quick);
    if (away.effect === null) throw new Error("淡出的动画没有效果对象");
    away.effect.updateTiming({ fill: "forwards" });
    away.startTime = now;
    vacating.set(item, away);
  }
  const start = away.startTime;
  if (typeof start !== "number") throw new Error(`退场项淡出的起步时刻应是毫秒数，实为 ${String(start)}`);
  return start + fade.quick.duration * 1000;
}

/**
 * 新插入的按钮先停在全透明，等压着它的都让开再淡入，两者不叠着画：
 * - 滑过来的兄弟：右对齐的一行在「完整日志」右边插进两颗（加载转失败、运行转崩溃）时，「完整日志」左移一百来像素，正好横穿原位淡入的「收起」。
 *   兄弟的轨迹取让位挂在它身上的那一段：lib/reflow 走 morph 时起步时刻已钉下，关键帧就是整条弹簧轨迹。
 * - 原地退场的项：popLayout 把它钉在原处淡出，新按钮常落在同一处（「取消启动」「结束游戏」的位置上换上「收起」或修复、诊断按钮），
 *   它先淡掉（vacate），新按钮等它淡完。
 * 淡入挂在按钮本身、淡到按钮自己的透明度：外面那层（Appear）的入场照常，退场时外层淡出照样盖住它。
 * 新插入的项自己至多在新开的一行里从上一行下沿滑下来（lib/reflow），压不到别的行上，按它的终点比。
 * 让位没起动画（减少动画，或这次没有兄弟被挪动）、也没有退场项压着时没有可等的，照常淡入。
 * now 是提交后的第一帧跑 rAF 回调的那一刻，这一帧画出来之前两者都已挂上。不取 rAF 的时间戳：那是这一帧开始排的时刻，
 * 主线程前面压着长任务时会早于提交（开发构建里启动失败那次提交后的第一帧早了六十多毫秒，下一帧的时间戳一下追回一百多毫秒），
 * 钉在它上面的淡出在第二帧就走完了。
 */
function holdUntilClear(entering: readonly HTMLElement[], staying: readonly HTMLElement[], leaving: readonly HTMLElement[], vacating: WeakMap<Element, Animation>, now: number): void {
  // 组件测试的 jsdom 没有 getAnimations：那里不播动画，也就没有可等的让位
  const passages = staying.some((item) => typeof item.getAnimations !== "function") ? [] : staying.map(passageOf).filter((passage): passage is ActionPassage => passage !== null);
  // 提交之后、这一帧之前又换过一次时，已经原地回来的退场项不再淡出：那次提交没有它的淡出可撤，挂上就停在全透明
  const exiting = leaving.filter((item) => item.hasAttribute("inert"));
  if (passages.length === 0 && exiting.length === 0) return;
  const boxes = entering.map(actionBox);
  const vacated = exiting.flatMap((item) => {
    const box = actionBox(item);
    return boxes.some((target) => overlaps(box, target)) ? [{ box, at: vacate(item, now, vacating) }] : [];
  });
  entering.forEach((item, i) => {
    let at = passedAt(boxes[i], passages);
    for (const spot of vacated) {
      if (overlaps(spot.box, boxes[i]) && (at === null || spot.at > at)) at = spot.at;
    }
    if (at === null || at <= now) return;
    const fadeIn = playTween(buttonIn(item), [{ opacity: 0 }, {}], fade.in);
    if (fadeIn.effect === null) throw new Error("淡入的动画没有效果对象");
    fadeIn.effect.updateTiming({ fill: "backwards" });
    fadeIn.startTime = at;
  });
}

/** layerIn：动作行与详情正文是同一层，从列表点进来时与正文同起同停滑入。 */
function DetailActions({ session, controls, onClose, layerIn }: { session: SessionState; controls: IslandControls; onClose: () => void; layerIn: LayerMotion }) {
  const phase = session.phase;
  // 「完整日志」「查看诊断」与修复动作先关浮层再执行
  const leave = (work: () => void) => () => {
    onClose();
    work();
  };
  // 修复动作只用第一个按钮；第二个按钮（与实例是否固定 Java 有关）不在岛里出现
  const failure = phase === "failed" ? islandFailure(session) : null;
  // spawn_failed 的修复动作本身就是「完整日志」，不再重复一个同名按钮
  const showLogs = failure === null || failure.fix.kind !== "open_logs";
  // 取消启动、结束游戏（或游戏自己退出）后会话进入已结束，停留片刻整座岛就退场。这段时间里结束按钮留在原位、改为不可用：
  // 只删不补时让位无从接起（退场项被抽出布局的那一帧没有增删节点、也没有尺寸变化），右对齐的「完整日志」会右跳一个按钮宽，
  // 正落在刚点过的位置；留着则位移为 0，聚焦着的按钮也不把焦点丢回页面。留的是此前显示的那一个（加载中游戏就退出了也是「取消启动」）
  const live = liveEndAction(phase);
  const [shownEnd, setShownEnd] = useState(live);
  if (live !== null && live !== shownEnd) setShownEnd(live);
  const end = live !== null ? live : phase === "stopped" ? shownEnd : null;
  // 其余的增删（加载转运行、失败或崩溃）都有新按钮插入：退场的淡出并立即脱离布局，右对齐的其余按钮滑到新位置。
  // 动作行所在的底部那一层随外框沿 morph 形变，按钮的位移（换组、修复文案变长折行）走同一条弹簧才与外框下沿同拍到位。
  // 这些位移都来自按钮的增删（折行也是换上的那一套更宽），由增删观察在提交后的微任务里接住，与形变同一刻起步，不用补跑（sync）
  const reflow = useReflow<HTMLDivElement>("morph");
  const row = useRef<HTMLDivElement | null>(null);
  const attach = useCallback(
    (el: HTMLDivElement | null) => {
      if (el === null) return;
      row.current = el;
      const stop = reflow(el);
      return () => {
        row.current = null;
        if (typeof stop === "function") stop();
      };
    },
    [reflow],
  );
  // 上一次提交时在场的各项：换一套按钮时据此认出新插入的。每次提交都比一遍（只走 DOM、不读布局），
  // 按钮的集合由阶段、失败修复、结束按钮的去留拼成，按依赖写容易漏
  const present = useRef<ReadonlySet<Element> | null>(null);
  // 按钮上挂了淡出（vacate）的退场项。退场没播完又回来时 framer-motion 让同一个节点原地回来，那段淡出要撤掉，否则按钮停在全透明
  const [vacating] = useState(() => new WeakMap<Element, Animation>());
  useLayoutEffect(() => {
    const el = row.current;
    if (el === null) throw new Error("动作行没有挂上");
    const children = [...el.children].filter((child): child is HTMLElement => child instanceof HTMLElement);
    const items = children.filter((child) => !child.hasAttribute("inert"));
    const before = present.current;
    present.current = new Set(items);
    if (before === null) return;
    const entering = items.filter((item) => !before.has(item));
    if (entering.length === 0) return;
    for (const item of entering) {
      const away = vacating.get(item);
      if (away === undefined) continue;
      away.cancel();
      vacating.delete(item);
    }
    const staying = items.filter((item) => before.has(item));
    const leaving = children.filter((child) => child.hasAttribute("inert"));
    // 让位在增删观察的回调里起（提交后的微任务），到下一帧的 rAF 时已经建好；淡出与停住都在这一帧画出来之前挂上
    requestAnimationFrame(() => holdUntilClear(entering, staying, leaving, vacating, performance.now()));
  });
  return (
    <motion.div ref={attach} className={styles.actions} {...layerIn}>
      <Appear itemClassName={styles.action}>
        {showLogs && (
          <Button key="logs" variant="ghost" size="sm" onClick={leave(controls.openLogs)}>
            {ISLAND_COPY.fullLog}
          </Button>
        )}
        {end === "cancel" && (
          <Button key="cancel" variant="secondary" size="sm" icon="x" loading={live === "cancel" && controls.stopping} disabled={live !== "cancel"} focusableWhenDisabled onClick={controls.cancel}>
            {LAUNCH_COPY.cancel}
          </Button>
        )}
        {end === "stop" && (
          <Button key="stop" variant="secondary" size="sm" icon="stop" loading={live === "stop" && controls.stopping} disabled={live !== "stop"} focusableWhenDisabled onClick={controls.stop}>
            {LAUNCH_COPY.stopGame}
          </Button>
        )}
        {(phase === "failed" || phase === "crashed") && (
          <Button key="dismiss" variant="ghost" size="sm" onClick={controls.dismiss}>
            {LAUNCH_COPY.dismiss}
          </Button>
        )}
        {failure !== null && (
          <Button key="fix" variant="primary" size="sm" onClick={leave(() => controls.fix(failure.fix.kind))}>
            {failure.fix.label}
          </Button>
        )}
        {phase === "crashed" && (
          <Button key="crash" variant="primary" size="sm" onClick={leave(controls.openCrash)}>
            {LAUNCH_COPY.viewCrash}
          </Button>
        )}
      </Appear>
    </motion.div>
  );
}
