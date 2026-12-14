// 启动状态岛：标题栏中列的会话胶囊，任何页面都能看到游戏会话。有会话即出现，会话全部清空才退场。
// 收起时画 focusSession 选出的那一局，同时还有别的会话时旁边带「+N」。点开是详情：只有一局时直接是这一局
// （阶段清单、最近 4 行日志、动作）；多于一局时先列各局，点一行进入那一局的详情。动作都带那一局的会话 id，
// 经状态容器的会话动作与外层统一错误处理执行。
//
// 多局时的动效：收起时画的那一局换成另一个实例，胶囊里整面（方块、名字、第二段、状态点）按换行的口径交接，旧面上移淡出、
// 新面从下方升入，外框照常沿 morph 形变；「+N」按有尺寸的小标记出没，数变了只换字。详情里列表与单局详情是上下两层：
// 进到一局从右边滑入、回到列表从左边滑入，旧的一层同帧撤掉；列表的行增删留在流里淡入淡出，退场播完才离开布局、外框才形变。
//
// 退场动画期间外层拿到的会话是最后一帧的快照：显示按快照画；会话可能因为实例被删除而清空，
// 所以这里只按 id 查实例、查不到时退回 id 显示，不读必然存在的实例。
//
// 游戏日志每 100 ms 一批。状态岛按会话除日志以外的字段订阅，收起时日志怎么来都不重渲染；
// 展开后的最近几行由 LatestLogs 自己订阅，只有它跟着换。

import { AnimatePresence, motion, useIsPresent, useReducedMotionConfig, useTransform, type MotionValue, type Variants } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useReducer, useRef, useState, type Ref } from "react";
import { Icon } from "../art/Icon";
import { InstanceBlock } from "../art/iso/InstanceBlock";
import { ACTION_ERROR, CONFIRM_COPY, LAUNCH_COPY, LAUNCH_STAGES, PHASE_LABEL, SESSION_COPY, STOPPED_LABEL, failureCopy, type FailureFixKind } from "../copy/flows";
import type { InstanceSummary } from "../domain/adapt";
import { clock, formatElapsed, formatSpeed, percent } from "../domain/format";
import { useBreathPhase } from "../launch/breath";
import { instanceCover } from "../launch/cover";
import { useBlockCatalog } from "../mc/catalog";
import { useLaunchHost } from "../launch/host";
import { sessionDetail, sessionPhaseLabel } from "../launch/launchView";
import { fade, faceSwap, lineSwap, lineSwapFade, popMark, shake, springs, stepPane, stepPaneFade } from "../lib/motion";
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
import { Popover } from "../ui/Popover";
import { fillOffset, MIN_VISIBLE_PROGRESS, useSmoothProgress } from "../ui/ProgressBar";
import { ProgressRing } from "../ui/ProgressRing";
import { PercentOf } from "../ui/SmoothPercent";
import { ISLAND_COPY } from "../copy/shell";
import { useShell } from "./shell";
import styles from "./StatusIsland.module.css";
import type { Tier } from "./tier";

/** 胶囊高 34，圆角取高度一半；经 style 传给布局动画，宽度变化时圆角不被拉伸。 */
const ISLAND_RADIUS = 17;

export type IslandTone = "loading" | "running" | "danger" | "neutral";

export function islandTone(session: SessionState): IslandTone {
  if (isLoadingPhase(session.phase)) return "loading";
  if (session.phase === "running") return "running";
  if (session.phase === "failed" || session.phase === "crashed") return "danger";
  return "neutral";
}

export interface IslandSecond {
  /** 阶段文字；compact 档的加载与运行只留数字。 */
  label: string | null;
  /** 百分比或计时：放进固定宽的槽里，数字变化不改胶囊宽度。 */
  value: string | null;
}

/** 收起态的第二段：加载阶段「准备中 37%」（封顶 99%），运行「已运行 mm:ss」；compact 档用短格式。 */
export function islandSecond(session: SessionState, tier: Tier, now: number, stopping: boolean): IslandSecond {
  const compact = tier === "compact";
  const phase = session.phase;
  if (stopping && (isLoadingPhase(phase) || phase === "running")) return { label: SESSION_COPY.stopping, value: null };
  if (isLoadingPhase(phase)) {
    const pct = percent(session.progress, true);
    return { label: compact ? null : PHASE_LABEL[phase], value: pct };
  }
  switch (phase) {
    case "running": {
      if (session.runningSince === null) throw new Error("running 会话缺少运行起点");
      return { label: compact ? null : SESSION_COPY.runningLabel, value: formatElapsed(now - session.runningSince) };
    }
    case "stopped": {
      if (session.stopReason === null) throw new Error("stopped 会话缺少结束原因");
      if (session.stopReason === "cancelled") return { label: compact ? ISLAND_COPY.shortCancelled : STOPPED_LABEL.cancelled, value: null };
      return { label: compact ? ISLAND_COPY.shortEnded : STOPPED_LABEL[session.stopReason], value: null };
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

/** 加载百分比的占位：封顶 99%，数字等宽，任何一个百分比都不比它宽。 */
const PERCENT_PEAK = percent(1, true);

const LOADING_LABELS = [PHASE_LABEL.preparing, PHASE_LABEL.downloading, PHASE_LABEL.launching] as const;

/** 运行计时的占位：同样位数的 0。数字等宽，位数不变就同宽，跨过一小时才变。 */
function clockPeak(session: SessionState, now: number): string {
  if (session.runningSince === null) throw new Error("running 会话缺少运行起点");
  return formatElapsed(now - session.runningSince).replace(/\d/g, "0");
}

/**
 * 第二段的槽：这些候选叠在同一格里占宽，格宽取最宽的一条，显示的那一行不参与撑宽。
 * regular 与 wide 档在加载与运行期间把「正在结束…」和三个加载阶段一并列进来：点了结束、阶段推进时胶囊不变宽，
 * 换的只是格里的那一行。compact 档只占当前这一行：它为省宽而设，不为片刻的「正在结束…」常年多占一截，
 * 那一下交给胶囊的宽度形变。
 */
export function islandSlot(session: SessionState, tier: Tier, now: number, stopping: boolean): readonly IslandSecond[] {
  const phase = session.phase;
  const compact = tier === "compact";
  const ending: IslandSecond = { label: SESSION_COPY.stopping, value: null };
  if (isLoadingPhase(phase)) {
    if (compact) return [stopping ? ending : { label: null, value: PERCENT_PEAK }];
    return [...LOADING_LABELS.map((label) => ({ label, value: PERCENT_PEAK })), ending];
  }
  if (phase === "running") {
    const clock: IslandSecond = { label: compact ? null : SESSION_COPY.runningLabel, value: clockPeak(session, now) };
    if (compact) return [stopping ? ending : clock];
    return [clock, ending];
  }
  return [islandSecond(session, tier, now, stopping)];
}

/**
 * 胶囊的宽度只取决于这几样：档位、名字、第二段的槽（候选文案与数字占位的位数）、尾部有没有圆点、「+N」的数。
 * 交给布局动画做 layoutDependency：下载进度、百分比、运行计时、同一槽里换阶段文字这类重渲染不再逐次量一遍布局，
 * 否则运行中每秒都要量一次、再跑一段弹簧。
 */
export function islandLayoutKey(session: SessionState, tier: Tier, name: string, slot: readonly IslandSecond[], others: number): string {
  return JSON.stringify([tier, name, slot, islandTone(session), session.phase === "crashed", others]);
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
  // 只随收起时那一局的阶段、进度、时刻与结局变；日志与别的任务的下载进度都不让状态岛重渲染
  const session = useLauncherSelector(focusSession, sameSessionExceptLogs);
  // 别的会话只画个数：多一条少一条才重渲染
  const others = useLauncherSelector((s) => s.sessions.length - 1);
  return <AnimatePresence>{session !== null && <Island key="island" session={session} others={others} />}</AnimatePresence>;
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

const shakeVariants: Variants = {
  rest: { x: 0 },
  shake: { x: [...shake.x], transition: shake.transition },
};

/** 减少动画时的退场：位移与缩放在那时瞬时到位，留在退场里会先瞬缩、瞬移一下再淡出，所以只留透明度。 */
const FADE_OUT = { opacity: 0, transition: fade.out };

/**
 * 岛的入场起点，也是画出第一帧之前停着的目标：两处是同一个对象，挂载时 framer-motion 不建一段原地不动的动画。
 * 减少动画时缩放一步到位，停着时透明度为 0，跳的那一下看不见，不另备一份。
 */
const ISLAND_FROM = { opacity: 0, scale: 0.92 } as const;
const ISLAND_SHOW = { opacity: 1, scale: 1, transition: { ...springs.base, opacity: fade.in } } as const;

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

function Island({ session, others }: { session: SessionState; others: number }) {
  const actions = useLauncherActions();
  const instance = useLauncherSelector((s) => findInstance(s, session.instanceId));
  const { tier } = useShell();
  const host = useLaunchHost();
  const present = useIsPresent();
  const reduced = useReducedMotionConfig() === true;
  // 岛挂上之后才换上来的那一面与「+N」播入场；挂载时就在的跟着整座岛入场
  const mounted = useMounted();
  // 入场等挂载后的第一帧画出来才起步：点击启动那次提交之后同一个任务里还有几十毫秒的工作，入场从提交就计时的话，
  // 第一帧画出来时淡入已走掉大半。键与 hold 都不变，一座岛只入场一次：换阶段、换一局都不重播
  const painted = usePaintedOnce("island", true);
  const [open, setOpen] = useState(false);
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  // 「正在结束」是纯界面态，按会话 id 记：确认结束或点了取消、IPC 还没返回的这段时间；超时由动作本身以错误结束
  const [stopping, setStopping] = useState<ReadonlySet<string>>(() => new Set());
  const swapFocus = useRef<SwapFocus | null>(null);
  const close = useCallback(() => {
    swapFocus.current = null;
    setOpen(false);
  }, []);
  const multi = others > 0;
  // 多于一局时详情先是列表，点了哪一行才是哪一局；那一局被收起或停留到点拿掉了就回到列表。浮层关上即忘掉选过哪一局
  const [picked, setPicked] = useState<string | null>(null);
  const pickedSession = useLauncherSelector((s) => (picked === null ? null : sessionById(s, picked)), sameSessionExceptLogs);
  if (picked !== null && (!open || pickedSession === null)) {
    // 浮层开着、退回的是列表时，焦点原在那一局的详情里（多半是刚点的「收起」），跟着落到列表里，不掉回页面
    if (open && multi) swapFocus.current = { to: "first" };
    setPicked(null);
  }
  const shown = multi ? pickedSession : session;
  const shownInstance = useLauncherSelector((s) => (shown === null ? undefined : findInstance(s, shown.instanceId)));
  // 详情里画的那一局；为 null 时详情是列表
  const detail = shown === null ? null : { session: shown, instance: shownInstance, name: instanceName(shown, shownInstance) };
  // 计时只在有运行中的局要画时走：收起的胶囊在运行，或列表、选中的那一局里有运行中的
  const anyRunning = useLauncherSelector((s) => s.sessions.some((x) => x.phase === "running"));
  const now = useRunningNow(session.phase === "running" || (open && multi && anyRunning));
  const name = instanceName(session, instance);
  const tone = islandTone(session);
  const second = islandSecond(session, tier, now, stopping.has(session.taskId));
  const slot = islandSlot(session, tier, now, stopping.has(session.taskId));
  const loading = isLoadingPhase(session.phase);
  const layoutKey = islandLayoutKey(session, tier, name, slot, others);
  // 这座岛上画过加载的那一局。它进入运行时底边进度条与详情里的进度环先推满、留一拍再退场
  const [loadedTask, setLoadedTask] = useState(loading ? session.taskId : null);
  if (loading && loadedTask !== session.taskId) setLoadedTask(session.taskId);
  const finishing = useFinishing(loadingFinished(session, loadedTask), useCompletionHold()).has(session.taskId);
  const progressShown = loading || finishing;
  // 底边进度条的平滑放在不随阶段换行的这一层，胶囊上的百分数直接读它，换行时新行不另起弹簧。字与条读的是同一条平滑，
  // 只是进度刚离开 0 时条不短于 MIN_VISIBLE_PROGRESS、字照真实进度写，平滑过了这个下限之后两者才同数（见 useIslandProgress）。
  // 换了一局时平滑直接跳到新一局的进度，字与条一起跳，不从上一局停下的位置往回走
  const bar = useIslandProgress(session.progress, session.taskId);
  // 详情在加载期间开着：加载结束（进入运行、失败、取消）后阶段清单留到浮层关闭，停在最终状态。按会话 id 记留的是哪一局的，
  // 换看另一局时不沿用。清单连间距两百多像素，加载一结束就抽走会让日志与动作行上跳、浮层底边骤缩；关掉再打开时不在加载期就不画
  const shownLoading = shown !== null && isLoadingPhase(shown.phase);
  const [stagesFor, setStagesFor] = useState<string | null>(null);
  if (open && shown !== null && shownLoading && stagesFor !== shown.taskId) setStagesFor(shown.taskId);
  if (!open && stagesFor !== null) setStagesFor(null);
  const stages = shown !== null && (shownLoading || stagesFor === shown.taskId);
  // 列表里退场的行留在流里淡完才离开布局：那一刻记一笔，浮层的布局键在那次提交变，外框在真正变矮时形变
  const [settled, markSettled] = useReducer((n: number) => n + 1, 0);
  // 列表的结构只随行的增删变
  const listKey = useLauncherSelector((s) => listLayoutKey(s.sessions, settled));
  // 多局时的单局详情顶上多一行「返回列表」，与只有一局时的结构不同
  const detailKey = shown === null ? listKey : multi ? `picked:${detailLayoutKey(shown, stages)}` : detailLayoutKey(shown, stages);
  // 列表与单局详情互换时的来向：渲染时就定下，新的一层挂上的那次提交按它起步。浮层关着时归零，下次打开的第一层不滑
  const view: DetailView = detail === null ? "list" : "detail";
  const [layer, setLayer] = useState<{ view: DetailView; dir: LayerDir }>({ view, dir: 0 });
  if (layer.view !== view || (!open && layer.dir !== 0)) setLayer({ view, dir: !open ? 0 : view === "detail" ? 1 : -1 });
  const layerIn = layerMotion(layer.dir, reduced);
  // 清单出没时外框沿 morph 形变，被挤开的日志区要走同一条弹簧，否则先于外框下沿到位、与它分开动。
  // 这里的位移只来自清单的增删（Appear 的进出，正文里没有自己变尺寸的布局节点），增删观察报在提交后的微任务里，
  // 与外框的形变同一刻起步，不用在形变节点上补跑（sync）
  const detailReflow = useReflow<HTMLDivElement>("morph");
  const countMark = reduced ? popMark.reduced : popMark.glyph;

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
      {/* 崩溃时整座岛（描边与底色连同内容）抖一次。抖动放在外面这层：岛自己的 transform 归布局动画与入场、退场 */}
      <motion.span className={styles.shaker} variants={shakeVariants} initial={false} animate={session.phase === "crashed" ? "shake" : "rest"}>
        <motion.button
          ref={setAnchor}
          type="button"
          layout
          layoutDependency={layoutKey}
          className={styles.island}
          data-tone={tone}
          data-open={open || undefined}
          aria-label={multi ? ISLAND_COPY.labelWithOthers(name, islandSecondText(second), others) : ISLAND_COPY.label(name, islandSecondText(second))}
          aria-expanded={open}
          aria-haspopup="dialog"
          style={{ borderRadius: ISLAND_RADIUS }}
          initial={ISLAND_FROM}
          animate={painted ? ISLAND_SHOW : ISLAND_FROM}
          exit={reduced ? FADE_OUT : { opacity: 0, scale: 0.96, transition: fade.out }}
          transition={{ layout: springs.morph }}
          onClick={() => setOpen((v) => !v)}
        >
          <motion.span
            className={styles.row}
            layout="position"
            layoutDependency={layoutKey}
            // 与外框同一枚弹簧：不写就落到根部的 base，外框入场缩放未完时变宽，内容会和外框分开动
            transition={{ layout: springs.morph }}
          >
            {/* 收起时画的那一局换了实例时整面交接：旧面抽出布局、叠在原处上移淡出，新面从下方升入；同一实例重新启动不换面。
                行本身常驻：它是退场项的定位基准，也是减少动画时按下降透明度的那一层（面上的透明度归交接，样式表盖不过） */}
            <AnimatePresence mode="popLayout">
              <IslandFace
                key={session.instanceId}
                enter={mounted.current}
                session={session}
                instance={instance}
                name={name}
                second={second}
                slot={slot}
                tone={tone}
                progress={loading ? bar.smooth : null}
                reduced={reduced}
              />
            </AnimatePresence>
            {/* 同时还有几条会话（含已结束还停着的）；数已并入胶囊的可访问名称。按有尺寸的小标记出没（从 0.8 弹出，退场原地淡出），
                退场时立即脱离布局，外框按没有它的宽度形变；数变了只换字。换了一局、前面那一面变宽变窄时它沿 morph 滑到新位置，
                与外框右沿同起同停，不先跳过去等外框追上 */}
            <AnimatePresence mode="popLayout">
              {multi && (
                <motion.span
                  key="more"
                  className={styles.more}
                  aria-hidden="true"
                  layout="position"
                  layoutDependency={layoutKey}
                  transition={{ layout: springs.morph }}
                  initial={mounted.current ? countMark.initial : false}
                  animate={countMark.animate}
                  exit={countMark.exit}
                >
                  {ISLAND_COPY.more(others)}
                </motion.span>
              )}
            </AnimatePresence>
          </motion.span>
          <AnimatePresence>{progressShown && <IslandBar key="bar" fill={bar.fill} />}</AnimatePresence>
        </motion.button>
      </motion.span>
      <span className="sk-sr-only" aria-live="polite">
        {ISLAND_COPY.announce(name, sessionPhaseLabel(session))}
      </span>
      {/* 内容结构变了（清单出没、动作行换一套按钮、列表与单局互换）时外框沿 morph 形变到新高度；动作行在底部那一层，跟着外框下沿走 */}
      <Popover
        open={open && present}
        anchor={anchor}
        onClose={close}
        placement="bottom"
        autoFocus
        aria-label={detail === null ? ISLAND_COPY.listLabel : ISLAND_COPY.detailsLabel(detail.name)}
        className={styles.detailPanel}
        layoutKey={detailKey}
        footer={detail === null ? undefined : <DetailActions session={detail.session} controls={controlsFor(detail.session, detail.name)} onClose={close} layerIn={layerIn} />}
      >
        {/* 列表与单局详情各是一层，按 view 换节点：新的一层从来向一侧滑入，旧的一层同帧撤掉 */}
        <motion.div key={view} ref={detailReflow} className={styles.detail} {...layerIn}>
          {detail === null ? (
            <SessionList
              now={now}
              stopping={stopping}
              controlsFor={controlsFor}
              onPick={pick}
              focusRow={(taskId) => focusOnSwap((want) => want.to === "first" || (want.to === "row" && want.taskId === taskId))}
              loading={loading ? { taskId: session.taskId, progress: bar.smooth } : null}
              onSettled={markSettled}
            />
          ) : (
            <>
              {/* 只剩一局时它随之退场（淡出并脱离布局），下面的内容由正文的让位接住 */}
              <Appear itemClassName={styles.back}>
                {multi && (
                  <Button key="back" ref={focusOnSwap((want) => want.to === "back")} variant="ghost" size="sm" icon="chevron-left" onClick={back}>
                    {ISLAND_COPY.backToList}
                  </Button>
                )}
              </Appear>
              {/* 收起时画的那一局才有底边进度条与推满的那一拍；别的局只在加载中画环（同一时刻只有一局在加载，它就是收起时画的那一局） */}
              <DetailHead session={detail.session} instance={detail.instance} name={detail.name} now={now} ring={detail.session.taskId === session.taskId ? progressShown : isLoadingPhase(detail.session.phase)} />
              {/* 换了一次启动（taskId 变）时清单重新挂载，勾号按新的这次启动算 */}
              <Appear>{stages && <StageList key={detail.session.taskId} session={detail.session} />}</Appear>
              <LatestLogs sessionId={detail.session.taskId} />
            </>
          )}
        </motion.div>
      </Popover>
    </>
  );
}

interface IslandFaceProps {
  /** popLayout 把退场的那一面抽出布局时要量它，由 AnimatePresence 递进来。 */
  ref?: Ref<HTMLSpanElement>;
  /** 岛挂上之后才换上来的：播入场。挂载时就在的跟着整座岛入场。 */
  enter: boolean;
  session: SessionState;
  instance: InstanceSummary | undefined;
  name: string;
  second: IslandSecond;
  slot: readonly IslandSecond[];
  tone: IslandTone;
  /** 加载中时底边进度条的那条平滑，百分数直接读它。 */
  progress: MotionValue<number> | null;
  reduced: boolean;
}

/**
 * 胶囊里画一局的那一面：方块、名字、第二段与状态点。收起时画的那一局换成另一个实例时整面换成新节点，与启动胶囊的阶段名换行同一口径
 * （lineSwap，减少动画时 lineSwapFade）：旧面上移淡出，新面从下方升入。新面等画出第一帧才起步：换面多发生在点击启动的那次提交里，
 * 那一帧可能很长，从提交就计时的话第一帧画出来时升入已走掉一截。
 * 状态点的呼吸相位按这一面自己的点对齐：交接途中新旧两面各有一个点，共用一个引用的话旧面卸下时会把新面的引用清掉。
 */
function IslandFace({ ref, enter, session, instance, name, second, slot, tone, progress, reduced }: IslandFaceProps) {
  const catalog = useBlockCatalog();
  // 冻结挂载那一刻的值：岛挂上之后每次渲染给的都为真，已经显示着的这一面不能因此退回起点
  const [entering] = useState(enter);
  const painted = usePaintedOnce("face", entering);
  const dotRef = useRef<HTMLSpanElement>(null);
  useBreathPhase(dotRef, tone === "running");
  return (
    <motion.span
      ref={ref}
      className={styles.focus}
      variants={reduced ? lineSwapFade : lineSwap}
      initial={entering ? "enter" : false}
      animate={painted ? "show" : "enter"}
      exit="leave"
    >
      <span className={styles.blockFrame} aria-hidden="true">
        {instance !== undefined && <InstanceBlock instanceId={instance.id} cover={instanceCover(instance, catalog)} width={20} />}
      </span>
      <span className={styles.name}>{name}</span>
      <span className={styles.second}>
        {/* 阶段文字一变整行换掉（旧行上移淡出、新行从下方升入，与启动胶囊的阶段名同一套），百分比与计时在行内原地走。
            新旧两行与占宽的候选叠在同一格里交接，格宽只取候选，换行时胶囊不变宽。
            首帧那一行跟着这一面入场，不单独播；行里只有文字、没有之后才挂载的动画元素，initial={false} 封不住别的入场 */}
        <AnimatePresence initial={false}>
          <motion.span
            key={second.label === null ? "value-only" : `label:${second.label}`}
            className={styles.face}
            variants={reduced ? lineSwapFade : lineSwap}
            initial="enter"
            animate="show"
            exit="leave"
          >
            <SecondText second={second} progress={progress} />
          </motion.span>
        </AnimatePresence>
        {slot.map((candidate) => (
          <span key={islandSecondText(candidate)} className={styles.reserve} aria-hidden="true">
            <SecondText second={candidate} progress={null} />
          </span>
        ))}
      </span>
      {/* 状态点退场时立即脱离布局：外框的宽度动画按没有它的宽度量，淡完那一帧不再跳一次。
          出没走小标记的 dot 档：从 0 弹出并淡入，退场淡出缩到 0.6；减少动画只淡入淡出 */}
      <AnimatePresence mode="popLayout">
        {tone === "running" && (
          <motion.span key="running" className={styles.runningDot} {...(reduced ? popMark.reduced : popMark.dot)} aria-hidden="true">
            {/* 呼吸在里面这层：退场的透明度写在外层的内联样式上，CSS 动画要是也挂在外层会盖过它，只能在退场时撤掉呼吸，
                点就从呼吸中途跳回满亮再淡出。分两层后两者相乘，退场途中呼吸照常走 */}
            <span ref={dotRef} className={styles.breathing} />
          </motion.span>
        )}
        {session.phase === "crashed" && <motion.span key="danger" className={styles.dangerDot} {...(reduced ? popMark.reduced : popMark.dot)} aria-hidden="true" />}
      </AnimatePresence>
    </motion.span>
  );
}

/**
 * 第二段一行的内容：显示的那一行与占宽的候选同一结构，候选量出来的宽度才和显示时一致。
 * 显示的那一行在加载中传 progress：底边进度条的那个平滑值本身，百分数直接读它，字与条逐帧同数，不随每次上报跳字。
 * 不各行另起一条平滑：新行的弹簧从零速起步，换行时条正带着速度走，字会一路落后几个百分点。
 * 退场中的旧行留着它最后一次渲染时的 progress，照样逐帧读这个值：交叉淡化的那一百多毫秒里两行写同一个数，只有标签不同。
 * 旧行要是停在换行那一刻的数，条正带着速度走时同屏会有两个相差十几点的百分数。候选只写占位的数字。
 */
function SecondText({ second, progress }: { second: IslandSecond; progress: MotionValue<number> | null }) {
  return (
    <>
      {second.label !== null && <span>{second.label}</span>}
      {second.value !== null && (progress === null ? <span className={styles.value}>{second.value}</span> : <PercentOf className={styles.value} value={progress} />)}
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
 * 节拍放在只画这一行字的小段里（与下载任务页的 TaskMeta 同一做法）：到点补字时只重画这一行，胶囊与详情的其余部分不跟着重渲染，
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
 * 状态岛的进度：胶囊上的百分数读 smooth，底边进度条的填充位移读 fill。
 * 字从 0% 起、照真实进度写，smooth 不带最少显示长度；条在进度大于 0 时不短于 MIN_VISIBLE_PROGRESS。
 * 下限不能加在逐帧平滑之后（离开 0 的第一帧一下冒出那一截），也不能放进 smooth 的终点（字会从 2% 起跳），
 * 所以下限自己是一条同样平滑的值：目标大于 0 时从 0 弹到 MIN_VISIBLE_PROGRESS，换一局时与 smooth 按同一规则跳，条取两者的较大者。
 * 下限的终点就是 MIN_VISIBLE_PROGRESS，smooth 过了它之后条取的就是 smooth 本身，字与条按构造同数。
 */
export function useIslandProgress(progress: number, track: string): { smooth: MotionValue<number>; fill: MotionValue<string> } {
  const bar = useSmoothProgress(progress, track);
  const floor = useSmoothProgress(bar.target > 0 ? MIN_VISIBLE_PROGRESS : 0, track);
  const fill = useTransform([bar.smooth, floor.smooth], ([p, min]: number[]) => fillOffset(Math.max(p, min)));
  return { smooth: bar.smooth, fill };
}

function IslandBar({ fill }: { fill: MotionValue<string> }) {
  return (
    <motion.span className={styles.barTrack} aria-hidden="true" exit={{ opacity: 0, transition: fade.out }}>
      <motion.span className={styles.barFill} style={{ x: fill }} />
    </motion.span>
  );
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

/**
 * 详情浮层的布局键：浮层的结构只随这几样变，变了浮层才量一次布局、外框形变到新高度。
 * - 阶段清单在不在、是哪一次启动的（stages 为清单此刻画不画）；
 * - 动作行是哪一套按钮：随阶段换（三个加载阶段是同一套），失败时还看修复动作的文案，文案长短决定动作行折不折行。
 * 进度、速度、日志、计时这类高频重渲染不换键。加载或运行结束后结束按钮留在原位、结构其实没变，键照样换一次：只多量一次，量出来没变就不动。
 */
export function detailLayoutKey(session: SessionState, stages: boolean): string {
  const fix = session.phase === "failed" ? islandFailure(session).fix.label : null;
  return JSON.stringify([stages ? session.taskId : null, isLoadingPhase(session.phase) ? "loading" : session.phase, fix]);
}

/** 结束这一局的按钮：加载中是「取消启动」，运行中是「结束游戏」。 */
type EndAction = "cancel" | "stop";

function liveEndAction(phase: SessionState["phase"]): EndAction | null {
  if (isLoadingPhase(phase)) return "cancel";
  return phase === "running" ? "stop" : null;
}

/**
 * 会话列表的布局键：行的增删时才换，浮层只在这时量布局、外框形变到新高度。行高不随阶段与行尾的按钮变：阶段文字、计时、
 * 换一个动作按钮都在一行之内换，不换键。行退场时留在流里淡出、播完才移除，真正变矮在那次提交，settled 是那一刻记的一笔。
 */
export function listLayoutKey(sessions: readonly SessionState[], settled: number): string {
  return JSON.stringify(["list", settled, ...sessions.map((s) => s.taskId)]);
}

/** 正在加载的那一局与底边进度条的那条平滑：列表里那一行的百分数直接读它，与胶囊上的同数。 */
interface LoadingProgress {
  taskId: string;
  progress: MotionValue<number>;
}

/**
 * 多于一局时详情里的列表：各局按开局先后，一行是实例名与阶段（运行中写已运行时长），点它进入那一局的详情；
 * 行尾是这一局的动作。列表只在详情开着、且画列表时挂载，按各局除日志以外的字段订阅。
 * 列表挂上时就在的行跟着这一层出现；之后来的行淡入并从略小处落到位，走掉的行留在流里淡出（不进 popLayout：抽出流外的末行
 * 会挂在已经收上去的下沿之外），播完才离开布局，这时下面的行沿 morph 滑上来，与外框下沿同起同停。
 */
function SessionList({
  now,
  stopping,
  controlsFor,
  onPick,
  focusRow,
  loading,
  onSettled,
}: {
  now: number;
  stopping: ReadonlySet<string>;
  controlsFor: (session: SessionState, name: string) => IslandControls;
  onPick: (taskId: string) => void;
  focusRow: (taskId: string) => (el: HTMLButtonElement | null) => void;
  loading: LoadingProgress | null;
  onSettled: () => void;
}) {
  const sessions = useLauncherSelector((s) => s.sessions, sameSessionsExceptLogs);
  const mounted = useMounted();
  const list = useReflow<HTMLUListElement>("morph");
  return (
    <>
      <p className={styles.listTitle}>{ISLAND_COPY.listTitle(sessions.length)}</p>
      <ul ref={list} className={styles.sessions} aria-label={ISLAND_COPY.listLabel}>
        <AnimatePresence onExitComplete={onSettled}>
          {sessions.map((s) => (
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
            />
          ))}
        </AnimatePresence>
      </ul>
    </>
  );
}

/**
 * 列表一行的阶段文字：与胶囊第二段同一套写法。加载中的那一行（同一时刻只有一局在加载，它就是胶囊上画的那一局）的百分数
 * 读底边进度条的那条平滑，浮层开着时胶囊与这一行写同一个数。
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
  const second = islandSecond(session, "wide", now, stopping);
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
          {/* 阶段文字一变整行换掉，与胶囊第二段同一套（lineSwap）；百分比与计时在行内原地走。新旧两行叠在同一格里交接 */}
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
