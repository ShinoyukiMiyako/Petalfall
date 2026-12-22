// 「继续游玩」大卡：默认停在最晚启动的实例上；多实例时指针在大卡内拨滚轮（或触控板滑动、点右侧纵向刻度、聚焦后按方向键）
// 即可在全部实例之间顺滑切换，无需二级下拉菜单。
//
// 外框作为带微凹底衬（--sk-bg-2）的端正圆角卡槽：平时静止就是一张严整贴边的单卡；拨滚轮时，当前与目标两张 100% 不透明的
// 完整圆角实心卡（各自带独立的圆角裁切与满版封面）隔着真实卡缝在纵向连续轨道上滑替，落锁后严丝合缝贴满外框，
// 不歪斜越界、底图不脱离卡框、两层文字绝不半透明叠影。减少动画时退化为无位移的纯透明度交叉淡化。
//
// 加载、出错、没有实例与实例卡槽始终在同一个卡片节点里，只换里面的内容：卡片不重挂，页面入场就不会重播。

import { AnimatePresence, animate, motion, useIsPresent, useMotionValue, useReducedMotionConfig, useTransform, type AnimationPlaybackControls, type MotionValue } from "framer-motion";
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type Ref,
  type RefObject,
} from "react";
import { Icon } from "../../art/Icon";
import { InstanceBlock } from "../../art/iso/InstanceBlock";
import type { InstanceCover } from "../../art/iso/covers";
import { BOOT_SLICE_ERROR, GAME_DIR_SWITCH_COPY, gameDirSwitchReason, SLOW_LOADING_HINT } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatRelative } from "../../domain/format";
import { recognizedLoader } from "../../domain/rules";
import { useCoverBackdrop, useInstanceCover, type CoverBackdropProps } from "../../launch/cover";
import { LaunchCapsule } from "../../launch/LaunchCapsule";
import { useLoadingGate } from "../../lib/loading-gate";
import { fade, heroSlotPose, heroTrackReduced, heroTrackSpring } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useMounted } from "../../lib/useMounted";
import { cssVars, cx } from "../../lib/util";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { describeError } from "../../state/errors";
import { useLauncherActions, useLauncherSelector, useNow } from "../../state/launcher";
import { useGameDirectories } from "../../state/queries/catalog";
import { useInstanceContent } from "../../state/queries/instance";
import { readScreenshots, useScreenshots } from "../../state/screenshots";
import { activeSession, findInstance, gameDirInUse } from "../../state/selectors";
import type { SliceStatus } from "../../state/store";
import { Button } from "../../ui/Button";
import { Card, type ResponsiveValue } from "../../ui/Card";
import { Cover } from "../../ui/Cover";
import { EmptyState } from "../../ui/EmptyState";
import { Loadable } from "../../ui/Loadable";
import { LoaderTag } from "../../ui/LoaderTag";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { switchSuggestion } from "../shared/switch-suggestion";
import { useSwitchDirectory } from "../shared/useSwitchDirectory";
import { HOME_COPY } from "./copy";
import { createWheelAccumulator, heroTags, latestWorld, wheelStep, worldName, wrapDeckIndex, type HeroTag } from "./instances";
import { SKELETON_SIZE } from "./layout";
import { useReportOnce } from "./report";
import s from "./home.module.css";

const RAIL_MAX_DOTS = 7;
const FALLBACK_STAGE_HEIGHT = 272;
/** 卡槽内同时常驻保活的图片底图（截图或自定义背景）卡片上限，兼顾零卡顿切换与显存预算。 */
const DECK_RESIDENT_MEDIA_LIMIT = 12;
/** 首张大卡挂稳后再逐个后台探测其余实例是否有截图并预热画布，不抢首屏挂载帧。 */
export const HERO_PREWARM_DELAY_MS = 120;
const EMPTY_SLOTS: readonly number[] = [];

function skipHeroShots(inst: InstanceSummary): boolean {
  return (
    inst.background !== "follow" ||
    inst.placeholder ||
    inst.status === "installing" ||
    inst.status === "broken" ||
    (inst.lastPlayedAt === null && (inst.playtimeMin === null || inst.playtimeMin === 0))
  );
}

function hasConfiguredHeroImage(inst: InstanceSummary): boolean {
  return inst.background === "image" && inst.backgroundImage !== null;
}

function nearestCandidateSlot(slots: readonly number[], p: number): number | null {
  if (slots.length === 0) return null;
  if (slots.length === 1) return slots[0];
  let best = slots[0];
  let bestDist = Math.abs(best - p);
  for (let i = 1; i < slots.length; i++) {
    const dist = Math.abs(slots[i] - p);
    if (dist < bestDist) {
      best = slots[i];
      bestDist = dist;
    }
  }
  return best;
}

export interface ContinueCardProps {
  span: ResponsiveValue;
  /** 按最晚启动排好序的实例序列；实例列表读完且一个实例都没有时为空数组。 */
  deck: readonly InstanceSummary[];
}

/** 一轮读取落定后画在卡里的结论：列表读取出错，或列表已读完。 */
type Outcome = Exclude<SliceStatus, { kind: "loading" }>;

/** 卡里这一面是什么：出错、没有实例，或实例卡槽（实例之间切换由 HeroFrame 内部处理）。 */
function faceOf(outcome: Outcome, deck: readonly InstanceSummary[]): "error" | "empty" | "hero" {
  if (outcome.kind === "error") return "error";
  return deck.length === 0 ? "empty" : "hero";
}

export function ContinueCard({ span, deck }: ContinueCardProps) {
  const status = useLauncherSelector((s) => s.status.instances);
  const outcome: Outcome | null = status.kind === "loading" ? null : status;
  // 上一次落定的结论。读取出错后点重试的这一轮不开加载门：错误面留在原处、重试按钮转圈，结果回来再原位换掉。
  const [settled, setSettled] = useState<Outcome | null>(outcome);
  if (outcome !== null && outcome !== settled) setSettled(outcome);
  const retryingFrom = outcome === null && settled !== null && settled.kind === "error" ? settled : null;
  const gate = useLoadingGate(outcome === null && retryingFrom === null);
  const shown = outcome !== null ? outcome : retryingFrom;
  const stage = gate.view === "content" && shown !== null && faceOf(shown, deck) === "hero";

  return (
    <Card span={span} padding="none" clip className={cx(s.rowOne, stage && s.slotStage)}>
      <Loadable view={gate.view} skeleton={<HeroSkeleton />} className={s.heroLoadable} contentClassName={s.heroLoaded}>
        {() => {
          const drawn = outcome !== null ? outcome : retryingFrom;
          if (drawn === null) throw new Error("实例列表还在加载，却要画大卡内容");
          return (
            <FaceSwap face={faceOf(drawn, deck)} className={s.heroLayer}>
              {drawn.kind === "error" ? <HeroError error={drawn.error} retrying={retryingFrom !== null} /> : deck.length === 0 ? <NoInstances /> : <HeroFrame deck={deck} />}
            </FaceSwap>
          );
        }}
      </Loadable>
      <HeroSlowHint slow={gate.slow} />
    </Card>
  );
}

interface FaceSwapProps {
  /** 这一面的身份；变了就是换一面。 */
  face: string;
  /** 每一面包裹层的类名，只用于布局。 */
  className: string;
  children: ReactNode;
}

/**
 * 卡里大状态互换（出错、没有实例、实例大卡）：新面淡入，旧面抽出布局、原地淡出，淡出期间不可交互。
 * 挂载时就在的那一面不单独淡入，跟着页面入场或骨架换内容的淡入走。
 */
function FaceSwap({ face, className, children }: FaceSwapProps) {
  const mounted = useMounted();
  return (
    <AnimatePresence mode="popLayout">
      <FaceLayer key={face} className={className} enter={mounted.current}>
        {children}
      </FaceLayer>
    </AnimatePresence>
  );
}

interface FaceLayerProps {
  ref?: Ref<HTMLDivElement>;
  enter: boolean;
  className: string;
  children: ReactNode;
}

function FaceLayer({ ref, enter, className, children }: FaceLayerProps) {
  const present = useIsPresent();
  return (
    <motion.div
      ref={ref}
      className={className}
      inert={!present}
      initial={enter ? { opacity: 0 } : false}
      animate={{ opacity: 1, transition: fade.in }}
      exit={{ opacity: 0, transition: fade.out }}
    >
      {children}
    </motion.div>
  );
}

function HeroError({ error, retrying }: { error: Error; retrying: boolean }) {
  const actions = useLauncherActions();
  const run = useRunner();
  return (
    <div className={s.heroCentered}>
      <EmptyState
        scene="error"
        compact
        title={BOOT_SLICE_ERROR.instances}
        body={describeError(error)}
        action={
          <Button variant="secondary" icon="refresh" loading={retrying} onClick={() => void run(() => actions.reload("instances"), BOOT_SLICE_ERROR.instances)}>
            {HOME_COPY.retry}
          </Button>
        }
      />
    </div>
  );
}

/**
 * 主页上只有这一面订阅目录列表：探测目录要摸盘，有实例时主页用不到它，也就不在回到主页时重读。
 */
function NoInstances() {
  const { openCreateInstance } = useShell();
  const { go } = useNav();
  const busy = useLauncherSelector(gameDirInUse);
  const dirs = useGameDirectories();
  const switchTo = useSwitchDirectory();
  const gate = useLoadingGate(dirs.status === "loading");

  const refreshDirs = dirs.refresh;
  useEffect(() => refreshDirs(), [refreshDirs]);

  return (
    <>
      <Loadable view={gate.view} skeleton={<HeroSkeleton />} className={s.heroLoadable} contentClassName={s.heroLoaded}>
        {() => {
          const suggestion = dirs.data === undefined ? null : switchSuggestion(dirs.data);
          return (
            <div className={s.heroCentered}>
              <EmptyState
                scene="sapling"
                compact
                title={suggestion === null ? HOME_COPY.continueEmptyTitle : GAME_DIR_SWITCH_COPY.emptyTitle}
                body={suggestion === null ? HOME_COPY.continueEmptyBody : GAME_DIR_SWITCH_COPY.emptyBody(suggestion.dir.name, suggestion.versions)}
                action={
                  <>
                    {suggestion !== null && (
                      <Button
                        variant="primary"
                        icon="folder-open"
                        disabledReason={gameDirSwitchReason(busy, suggestion.dir.available)}
                        onClick={() => void switchTo(suggestion.dir.path, suggestion.dir.name)}
                      >
                        {GAME_DIR_SWITCH_COPY.emptyAction(suggestion.dir.name)}
                      </Button>
                    )}
                    <Button variant={suggestion === null ? "primary" : "secondary"} icon="plus" onClick={() => openCreateInstance()}>
                      {HOME_COPY.createInstance}
                    </Button>
                    {suggestion === null && (
                      <Button variant="secondary" icon="compass" onClick={() => go({ page: "discover", kind: "modpack" })}>
                        {HOME_COPY.importModpack}
                      </Button>
                    )}
                  </>
                }
              />
            </div>
          );
        }}
      </Loadable>
      <HeroSlowHint slow={gate.slow} />
    </>
  );
}

function HeroSlowHint({ slow }: { slow: boolean }) {
  if (!slow) return null;
  return (
    <span
      className={s.heroSlowHint}
      style={cssVars({ "--hero-hint-start": `${SKELETON_SIZE.continueTag}px`, "--hero-hint-end": `${SKELETON_SIZE.deckBadge}px`, "--hero-hint-height": `${SKELETON_SIZE.buttonSm}px` })}
    >
      <motion.span className={cx(s.slowHint, s.ellipsis)} initial={{ opacity: 0 }} animate={{ opacity: 1, transition: fade.in }}>
        {SLOW_LOADING_HINT}
      </motion.span>
    </span>
  );
}

/**
 * 大卡骨架，逐行对着实心卡面画：顶行是「继续游玩」标签加右上角的序号（行高 30）；底部的标题区是名称、标签、信息行三行；
 * 再下面是胶囊。标题区与胶囊靠 margin-top: auto 压在底边，骨架与内容在同一张卡里的落点一致。
 */
function HeroSkeleton() {
  const { tier } = useShell();
  const block = tier === "compact" ? 96 : 128;
  return (
    <div className={s.heroFrame}>
      <div className={s.heroInner}>
        <div className={s.heroTop}>
          <Skeleton shape="block" width={SKELETON_SIZE.continueTag} height={SKELETON_SIZE.tagSm} radius="pill" />
          <span className={s.grow} />
          <Skeleton shape="block" width={SKELETON_SIZE.deckBadge} height={SKELETON_SIZE.tagSm} radius="pill" />
        </div>
        <div className={s.heroTitle}>
          <Skeleton shape="block" width="60%" height={tier === "wide" ? SKELETON_SIZE.heroNameWide : SKELETON_SIZE.heroName} radius="sm" />
          <Skeleton shape="block" width="40%" height={SKELETON_SIZE.tagSm} radius="pill" />
          <span className={s.heroLine}>
            <Skeleton shape="text" width="45%" />
          </span>
        </div>
        <div className={s.heroActions}>
          <Skeleton shape="block" width="50%" height={SKELETON_SIZE.capsule} radius="pill" />
        </div>
      </div>
      <span className={s.heroBlock}>
        <Skeleton shape="square" size={block} />
      </span>
    </div>
  );
}

function HeroTagView({ tag, inst }: { tag: HeroTag; inst: InstanceSummary }) {
  switch (tag.kind) {
    case "version":
      return (
        <Tag tone="outline" size="sm">
          {tag.mcVersion}
        </Tag>
      );
    case "loader":
      return <LoaderTag loader={recognizedLoader(inst)} version={inst.loaderVersion} size="sm" />;
    case "modpack":
      return (
        <Tag tone="outline" size="sm" icon="layers" className={s.heroPack}>
          <span className={s.ellipsis}>{HOME_COPY.modpack(tag.name, tag.version)}</span>
        </Tag>
      );
    case "mods":
      return (
        <Tag tone="outline" size="sm">
          {HOME_COPY.modCount(tag.count)}
        </Tag>
      );
  }
}

function useStageHeight(ref: RefObject<HTMLDivElement | null>): number {
  const [height, setHeight] = useState(0);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === null) throw new Error("继续游玩卡槽尚未挂载");
    setHeight(el.getBoundingClientRect().height);
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) {
        const next = entry.contentRect.height;
        setHeight((prev) => (prev === next ? prev : next));
      }
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref]);
  return height;
}

/**
 * 卡槽连续拨轮舞台：单条连续 MotionValue（progress）驱动当前及在途实心卡，
 * 连续快拨时从当前位置与瞬时速度平滑加减速，半路反向立即折返，落定后收掉离屏卡片。
 */
function HeroFrame({ deck }: { deck: readonly InstanceSummary[] }) {
  const stageRef = useRef<HTMLDivElement>(null);
  const measuredHeight = useStageHeight(stageRef);
  const reduced = useReducedMotionConfig() === true;
  const ids = useMemo(() => deck.map((item) => item.id), [deck]);
  const idsRef = useRef(ids);
  idsRef.current = ids;

  const [step, setStep] = useState(0);
  const stepRef = useRef(0);
  const progressMv = useMotionValue(0);
  const animRef = useRef<AnimationPlaybackControls | null>(null);
  const [range, setRange] = useState<readonly [number, number]>([0, 0]);
  const [shotMediaIds, setShotMediaIds] = useState<ReadonlySet<string>>(() => new Set());

  const markShotMedia = useCallback((id: string, hasShot: boolean) => {
    setShotMediaIds((prev) => {
      if (prev.has(id) === hasShot) return prev;
      const next = new Set(prev);
      if (hasShot) next.add(id);
      else next.delete(id);
      return next;
    });
  }, []);

  // 后台闲时预探测卡组中「跟随默认」的实例是否真有截图：有截图的提前挂载常驻层把大图解码画好，滚入滚出都不现解不卸载
  useEffect(() => {
    const candidates = deck.filter((inst, idx) => idx > 0 && !skipHeroShots(inst)).slice(0, DECK_RESIDENT_MEDIA_LIMIT);
    if (candidates.length === 0) return;
    let cancelled = false;
    const timer = setTimeout(() => {
      void (async () => {
        for (const inst of candidates) {
          if (cancelled) return;
          try {
            const shots = await readScreenshots(inst.id);
            if (cancelled) return;
            markShotMedia(inst.id, shots.length > 0);
          } catch {
            // 后台预热只探测是否有截图可常驻；读取失败不打扰当前卡面
          }
        }
      })();
    }, HERO_PREWARM_DELAY_MS);
    return () => {
      cancelled = true;
      clearTimeout(timer);
    };
  }, [deck, markShotMedia]);

  const topId = ids[0];
  const pinnedTopIdRef = useRef(topId);
  const activeIndex = wrapDeckIndex(step, 0, ids.length);
  const viewedIdRef = useRef(ids[activeIndex]);

  // 切卡不改当前选中的实例，拖进窗口的文件默认放进哪个实例要另外告诉外壳：放进画面上的这个
  const { registerPlaceDefault } = useShell();
  const shownId = ids[activeIndex];
  useEffect(() => registerPlaceDefault(shownId), [registerPlaceDefault, shownId]);

  const goToStep = useCallback(
    (nextStep: number) => {
      const list = idsRef.current;
      if (list.length <= 1 || nextStep === stepRef.current) return;
      let cur = progressMv.get();
      // 极快连续飞轮（一次滚过 4 张以上）时把落后太远的尾迹收近到 3 张之内，保持高速手感同时限制在途 DOM 卡片数量
      if (nextStep - cur > 3.5) {
        cur = nextStep - 3;
        progressMv.set(cur);
      } else if (cur - nextStep > 3.5) {
        cur = nextStep + 3;
        progressMv.set(cur);
      }
      const lo = Math.floor(Math.min(cur, nextStep));
      const hi = Math.ceil(Math.max(cur, nextStep));
      stepRef.current = nextStep;
      viewedIdRef.current = list[wrapDeckIndex(nextStep, 0, list.length)];
      setStep(nextStep);
      setRange((prev) => (prev[0] === lo && prev[1] === hi ? prev : [lo, hi]));

      animRef.current = animate(progressMv, nextStep, {
        ...(reduced ? heroTrackReduced : heroTrackSpring),
        onComplete: () => {
          if (stepRef.current !== nextStep) return;
          setRange([nextStep, nextStep]);
        },
      });
    },
    [progressMv, reduced],
  );

  // 外部启动新会话使榜首实例改变时平滑切回新榜首；仅增删其他实例时维持正在查看的那张不跳动（被删则回落榜首）
  useEffect(() => {
    if (ids.length === 0) return;
    if (topId !== pinnedTopIdRef.current) {
      pinnedTopIdRef.current = topId;
      viewedIdRef.current = topId;
      const curIdx = wrapDeckIndex(stepRef.current, 0, ids.length);
      if (ids[curIdx] !== topId) {
        const backOffset = curIdx <= ids.length / 2 ? -curIdx : ids.length - curIdx;
        goToStep(stepRef.current + (backOffset === 0 ? -1 : backOffset));
      }
      return;
    }
    const desired = viewedIdRef.current;
    const curIdx = wrapDeckIndex(stepRef.current, 0, ids.length);
    if (ids[curIdx] !== desired) {
      const nextIdx = Math.max(0, ids.indexOf(desired));
      viewedIdRef.current = ids[nextIdx];
      animRef.current?.stop();
      stepRef.current = nextIdx;
      setStep(nextIdx);
      progressMv.set(nextIdx);
      setRange([nextIdx, nextIdx]);
    }
  }, [goToStep, ids, progressMv, topId]);

  useEffect(() => () => animRef.current?.stop(), []);

  const multiple = ids.length > 1;

  // 非被动 wheel 监听：指针在卡槽内拨滚轮时拦截外层页面滚动并切换卡片；单实例时不拦截滚轮
  useEffect(() => {
    const el = stageRef.current;
    if (el === null || !multiple) return;
    const acc = createWheelAccumulator();
    const onWheel = (event: WheelEvent) => {
      if (event.ctrlKey) return;
      if (event.deltaX === 0 && event.deltaY === 0) return;
      event.preventDefault();
      const delta = wheelStep(event, acc, performance.now());
      if (delta !== 0) goToStep(stepRef.current + delta);
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [goToStep, multiple]);

  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.target !== event.currentTarget) return;
    const n = ids.length;
    if (event.key === "ArrowDown" || event.key === "ArrowRight") {
      event.preventDefault();
      goToStep(stepRef.current + 1);
    } else if (event.key === "ArrowUp" || event.key === "ArrowLeft") {
      event.preventDefault();
      goToStep(stepRef.current - 1);
    } else if (event.key === "Home") {
      event.preventDefault();
      const curIdx = wrapDeckIndex(stepRef.current, 0, n);
      if (curIdx !== 0) goToStep(stepRef.current - curIdx);
    } else if (event.key === "End") {
      event.preventDefault();
      const curIdx = wrapDeckIndex(stepRef.current, 0, n);
      if (curIdx !== n - 1) goToStep(stepRef.current + (n - 1 - curIdx));
    }
  };

  const slotsByIdx = new Map<number, number[]>();
  for (let k = range[0]; k <= range[1]; k++) {
    const idx = wrapDeckIndex(k, 0, ids.length);
    const list = slotsByIdx.get(idx);
    if (list === undefined) slotsByIdx.set(idx, [k]);
    else list.push(k);
  }

  const residentIdxSet = new Set<number>();
  for (let offset = 0; offset < deck.length && residentIdxSet.size < DECK_RESIDENT_MEDIA_LIMIT; offset++) {
    const idx = (activeIndex + offset) % deck.length;
    const inst = deck[idx];
    if (hasConfiguredHeroImage(inst) || (inst.background === "follow" && shotMediaIds.has(inst.id))) {
      residentIdxSet.add(idx);
    }
  }

  const renderedIndices: number[] = [];
  for (let idx = 0; idx < ids.length; idx++) {
    if (slotsByIdx.has(idx) || residentIdxSet.has(idx)) renderedIndices.push(idx);
  }

  return (
    <div
      ref={stageRef}
      className={s.heroFrame}
      data-sk-hover-host=""
      data-hero-deck={multiple ? "" : undefined}
      role={multiple ? "group" : undefined}
      aria-label={multiple ? HOME_COPY.deckLabel : undefined}
      aria-description={multiple ? HOME_COPY.deckHint : undefined}
      aria-keyshortcuts={multiple ? "ArrowUp ArrowDown Home End" : undefined}
      tabIndex={multiple ? 0 : undefined}
      onKeyDown={multiple ? onKeyDown : undefined}
    >
      {renderedIndices.map((idx) => (
        <SlotCardView
          key={ids[idx]}
          candidateSlots={slotsByIdx.get(idx) ?? EMPTY_SLOTS}
          targetStep={step}
          progressMv={progressMv}
          measuredHeight={measuredHeight}
          reduced={reduced}
          instanceId={ids[idx]}
          position={idx + 1}
          total={ids.length}
          onShotMediaChange={markShotMedia}
        />
      ))}
      {multiple && <SlotRail deck={deck} activeIndex={activeIndex} currentStep={step} onStepTo={goToStep} />}
    </div>
  );
}

function SlotRail({
  deck,
  activeIndex,
  currentStep,
  onStepTo,
}: {
  deck: readonly InstanceSummary[];
  activeIndex: number;
  currentStep: number;
  onStepTo: (nextStep: number) => void;
}) {
  const total = deck.length;
  const count = Math.min(total, RAIL_MAX_DOTS);
  const half = Math.floor(count / 2);
  const start = total <= RAIL_MAX_DOTS ? 0 : Math.max(0, Math.min(total - count, activeIndex - half));
  const indices = Array.from({ length: count }, (_, i) => start + i);
  return (
    <div className={s.slotRail}>
      {indices.map((idx) => (
        <button
          key={deck[idx].id}
          type="button"
          className={s.slotDot}
          data-active={idx === activeIndex ? "true" : undefined}
          aria-label={HOME_COPY.deckItem(idx + 1, total, deck[idx].name)}
          aria-current={idx === activeIndex ? "true" : undefined}
          onClick={() => onStepTo(currentStep + (idx - activeIndex))}
        />
      ))}
    </div>
  );
}

interface SlotCardViewProps {
  candidateSlots: readonly number[];
  targetStep: number;
  progressMv: MotionValue<number>;
  measuredHeight: number;
  reduced: boolean;
  instanceId: string;
  position: number;
  total: number;
  onShotMediaChange: (id: string, hasShot: boolean) => void;
}

function SlotCardView(props: SlotCardViewProps) {
  const inst = useLauncherSelector((s) => findInstance(s, props.instanceId));
  if (inst === undefined) return null;
  return <SlotCardBody {...props} inst={inst} />;
}

function SlotCardBody({
  inst,
  candidateSlots,
  targetStep,
  progressMv,
  measuredHeight,
  reduced,
  position,
  total,
  onShotMediaChange,
}: SlotCardViewProps & { inst: InstanceSummary }) {
  const cover = useInstanceCover(inst);
  const isTarget = candidateSlots.includes(targetStep);
  const isParked = candidateSlots.length === 0;
  const role = isTarget ? "front" : isParked ? "resident" : "leaving";
  const backdrop = useHeroBackdrop(inst, onShotMediaChange);
  const trackHeight = measuredHeight > 0 ? measuredHeight : FALLBACK_STAGE_HEIGHT;

  const y = useTransform(progressMv, (p) => {
    const slot = nearestCandidateSlot(candidateSlots, p);
    return slot === null ? 0 : heroSlotPose(slot - p, trackHeight, reduced).y;
  });
  const scale = useTransform(progressMv, (p) => {
    const slot = nearestCandidateSlot(candidateSlots, p);
    return slot === null ? 1 : heroSlotPose(slot - p, trackHeight, reduced).scale;
  });
  const opacity = useTransform(progressMv, (p) => {
    const slot = nearestCandidateSlot(candidateSlots, p);
    return slot === null ? 0 : heroSlotPose(slot - p, trackHeight, reduced).opacity;
  });
  const scrimOpacity = useTransform(progressMv, (p) => {
    const slot = nearestCandidateSlot(candidateSlots, p);
    return slot === null ? 0 : heroSlotPose(slot - p, trackHeight, reduced).scrim;
  });

  return (
    <motion.div
      className={s.slotCard}
      data-slot-card=""
      data-role={role}
      data-flow={isTarget ? "true" : undefined}
      inert={!isTarget}
      aria-hidden={!isTarget ? true : undefined}
      style={{ zIndex: isTarget ? 20 : isParked ? 0 : 10, y, scale, opacity }}
    >
      <div className={s.slotClip}>
        <Cover hue={cover.hue} seed={inst.id} height={measuredHeight} {...backdrop} retainBitmap shade="left" petalsClearLeft className={s.heroCover} />
        <motion.span className={s.slotScrim} aria-hidden="true" style={{ opacity: scrimOpacity }} />
        <HeroDetails inst={inst} cover={cover} position={position} total={total} />
      </div>
    </motion.div>
  );
}

/**
 * 大卡底图：玩家为该实例显式指定了背景（渐变花瓣、材质平铺或自定义图片）时照实例设置画；
 * 保持「跟随默认」时优先取最新一张游戏截图铺作宽屏剧照，尚未截图时回落渐变花瓣，避免把 16×16 材质贴图直接拉满八列大卡。
 */
function useHeroBackdrop(inst: InstanceSummary, onShotMediaChange: (id: string, hasShot: boolean) => void): CoverBackdropProps {
  const backdrop = useCoverBackdrop(inst);
  const skipShots = skipHeroShots(inst);
  const shots = useScreenshots(skipShots ? null : inst.id);
  const settledFollowShots = !skipShots && shots.status === "ready";
  const hasFollowShot = settledFollowShots && shots.data.length > 0;

  useEffect(() => {
    if (!settledFollowShots) return;
    onShotMediaChange(inst.id, hasFollowShot);
  }, [hasFollowShot, inst.id, onShotMediaChange, settledFollowShots]);

  if (inst.background !== "follow") return backdrop;
  if (hasFollowShot) {
    return { remoteUrl: shots.data[0].url, texture: null };
  }
  return { remoteUrl: null, texture: null };
}

interface HeroDetailsProps {
  inst: InstanceSummary;
  cover: InstanceCover;
  position: number;
  total: number;
}

function HeroDetails({ inst, cover, position, total }: HeroDetailsProps) {
  const { go } = useNav();
  const { tier } = useShell();
  const now = useNow(30_000);
  const mounted = useMounted();
  // 胶囊换面时按 morph 伸缩：「详情」用同一条弹簧让位，和胶囊的右缘一起走，中间不裂缝也不叠
  const actionsRef = useReflow<HTMLDivElement>("morph");

  const skipWorlds = inst.placeholder || inst.status === "installing" || inst.worldCount === 0 || (inst.worldCount === null && inst.status === "broken");
  const content = useInstanceContent(skipWorlds ? null : inst.id);
  useReportOnce(content.status === "error" ? content.error : null, HOME_COPY.worldsError);
  const world = content.status === "ready" ? latestWorld(content.data.worlds) : null;

  // 上次游玩的时刻要等这一局结束才更新，运行期间写它会把正在玩的实例说成昨天玩的。只取是否在运行，不随日志与加载进度重渲染
  const playing = useLauncherSelector((s) => activeSession(s, inst.id)?.phase === "running");
  const lastPlayed = inst.playError !== null ? HOME_COPY.lastPlayedUnknown : inst.lastPlayedAt === null ? HOME_COPY.neverPlayed : HOME_COPY.lastPlayed(formatRelative(inst.lastPlayedAt, now));
  const when = playing ? HOME_COPY.playing : lastPlayed;

  return (
    <div className={s.heroFace}>
      <div className={s.heroInner}>
        <div className={s.heroTop}>
          <Tag tone="accent" size="sm" icon="play" className={s.heroTag}>
            {HOME_COPY.continueTag}
          </Tag>
          <span className={cx(s.heroWhen, s.ellipsis)}>{when}</span>
          {total > 1 && (
            <Tag tone="outline" size="sm" icon="layers" className={s.deckBadge}>
              {HOME_COPY.deckPosition(position, total)}
            </Tag>
          )}
        </div>

        <div className={s.heroTitle}>
          <h2 className={s.heroName}>{inst.name}</h2>
          <div className={s.heroMeta}>
            {heroTags(inst).map((tag) => (
              <HeroTagView key={tag.kind} tag={tag} inst={inst} />
            ))}
          </div>
          <p className={s.heroLine}>
            <Icon name="clock" size={16} />
            <span>{inst.playtimeMin === null ? HOME_COPY.playtimeUnknown : HOME_COPY.playtime(inst.playtimeMin)}</span>
            {world !== null && (
              <motion.span
                key={worldName(world)}
                className={s.heroWorld}
                initial={mounted.current ? { opacity: 0 } : false}
                animate={{ opacity: 1, transition: fade.in }}
              >
                <span className={s.dot} aria-hidden="true" />
                <Icon name="world" size={16} />
                <span className={s.ellipsis}>{HOME_COPY.world(worldName(world))}</span>
              </motion.span>
            )}
          </p>
        </div>

        <div ref={actionsRef} className={s.heroActions}>
          <LaunchCapsule instanceId={inst.id} size="lg" onMorphStart={actionsRef.sync} />
          <Button size="lg" variant="ghost" className={s.heroDetails} iconRight="arrow-right" onClick={() => go({ page: "instance", id: inst.id, tab: "overview" })}>
            {HOME_COPY.details}
          </Button>
        </div>
      </div>
      <span className={s.heroBlock}>
        <InstanceBlock instanceId={inst.id} cover={cover} width={tier === "compact" ? 96 : 128} lift />
      </span>
    </div>
  );
}
