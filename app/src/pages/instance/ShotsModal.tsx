// 截图窗口：全部截图按日期分组、新的在前，可多选后一起移至回收站；点一张换成大图，可前后翻，能复制、打开所在文件夹、
// 设为卡面背景、移至回收站。网格与大图是同一个弹窗换内容，不叠第二个弹窗。
// 网格是虚拟列表：截图成百上千张时只画视口附近的几行，缩略图也只取视口附近的。

import { useVirtualizer } from "@tanstack/react-virtual";
import { motion, useReducedMotionConfig } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import { formatDate } from "../../domain/format";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { groupShotsByDay, SHOT_GAP, shotGridRows, shotTileHeight, type ShotGridRow } from "../../domain/screenshots";
import { fade } from "../../lib/motion";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { copyScreenshot, revealScreenshot, trashScreenshots, useScreenshots, type Screenshot } from "../../state/screenshots";
import { Button } from "../../ui/Button";
import { Checkbox } from "../../ui/Checkbox";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { LabelSlot } from "../../ui/LabelSlot";
import { Loadable } from "../../ui/Loadable";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { loadableView, ModuleError, useModuleView } from "./parts";
import { captureShotOrigin, ShotFlight, shotRect, shotThumb, takeShotPicture, visibleShotRect, type ShotFlightData, type ShotOrigin } from "./ShotFlight";
import { ShotFull, ShotThumb, useShotColumns } from "./ShotImage";
import { SHOTS_COPY, shotMoment } from "./shots-copy";
import styles from "./shots.module.css";

/** 打开时先看网格，还是直接看某一张。 */
export type ShotsModalStart = { kind: "grid" } | { kind: "view"; fileName: string; origin?: ShotOrigin | null };

/** 网格里的缩略图不窄于这个宽度，一行至多这么多张。 */
const GRID_MIN_TILE = 180;
const GRID_MAX_COLUMNS = 6;
/** 日期标题那一行的高度（px），与样式里 .dayRow 的高度一致。 */
const DAY_ROW = 44;

/**
 * 网格要把焦点交给的那一张，与它所在的行怎样放进视口。网格按对象认请求：同一张再交一次（从大图回来之后又移走了它前面的）
 * 也照样交。
 */
type GridFocus = { fileName: string; align: "center" | "auto" };

type Mode = { kind: "grid"; focus: GridFocus | null } | { kind: "view"; fileName: string; index: number };

export function ShotsModal({
  instanceId,
  queryId,
  start,
  open,
  onClose,
  thumbnails,
}: {
  instanceId: string;
  queryId: string | null;
  start: ShotsModalStart;
  open: boolean;
  onClose(): void;
  thumbnails?: RefObject<HTMLDivElement | null>;
}) {
  const shots = useScreenshots(queryId);
  const list = shots.status === "ready" ? shots.data : [];
  const [mode, setMode] = useState<Mode>(() =>
    start.kind === "grid" ? { kind: "grid", focus: null } : { kind: "view", fileName: start.fileName, index: Math.max(0, list.findIndex((s) => s.fileName === start.fileName)) },
  );
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  /** 从标题行的「选择」进了多选：一张没选也留在多选里。直接勾悬停出现的复选框进的多选，选空了就结束。 */
  const [picking, setPicking] = useState(false);
  const [trashing, setTrashing] = useState(false);
  const [gridOpened, setGridOpened] = useState(start.kind === "grid");
  const [origin, setOrigin] = useState(start.kind === "grid" ? null : start.origin ?? null);
  const [flight, setFlight] = useState<ShotFlightData | null>(null);
  const handledOrigin = useRef<ShotOrigin | null>(null);
  const pendingReturn = useRef<{ url: string; from: DOMRect; picture: HTMLCanvasElement } | null>(null);
  const grid = useRef<HTMLDivElement>(null);
  const viewer = useRef<HTMLDivElement>(null);
  const flightFrame = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotionConfig() === true;
  const clearFlight = useCallback(() => setFlight(null), []);
  const run = useRunner();
  const actions = useLauncherActions();
  const instances = useLauncherSelector((s) => s.instances);

  // 打开时重读一次：截图窗口开着的这段时间之外，玩家也会在资源管理器里删改截图
  const { refresh } = shots;
  useEffect(() => {
    if (queryId !== null) refresh();
  }, [queryId, refresh]);

  // 刚移走的那张不在列表里了：停在原来的位置上，也就是看下一张；最后一张移走后看新的最后一张，一张不剩时回到网格
  const viewIndex = mode.kind === "view" ? list.findIndex((s) => s.fileName === mode.fileName) : -1;
  const current = mode.kind !== "view" || list.length === 0 ? null : viewIndex >= 0 ? list[viewIndex] : list[Math.min(mode.index, list.length - 1)];
  const currentIndex = current === null ? -1 : list.indexOf(current);
  const viewing = current !== null;
  const preview = origin !== null && origin.url === current?.thumbUrl ? origin.picture : undefined;
  const activeFlight = reduced || (flight?.kind === "open" && flight.url !== current?.thumbUrl) ? null : flight;

  const openFrom = (target: HTMLElement) => {
    if (reduced || origin === null || handledOrigin.current === origin || preview === undefined) return;
    const to = shotRect(target);
    if (to === null) return;
    handledOrigin.current = origin;
    setFlight({ kind: "open", url: origin.url, from: origin.from, to, picture: origin.picture, hidden: [origin.thumb, target] });
  };

  const displayed = () => {
    const image = viewer.current?.querySelector<HTMLElement>("[data-shot-full]");
    if (reduced || image === undefined || image === null) return null;
    // 连续操作时从照片实际画到的位置起步，避免先跳到大图的终点。
    const movingFrame = activeFlight?.kind === "open" ? flightFrame.current : null;
    const from = shotRect(movingFrame ?? image);
    const picture = (movingFrame === null ? null : activeFlight?.picture) ?? takeShotPicture(image) ?? preview;
    return from !== null && picture !== undefined && picture !== null ? { from, picture, image } : null;
  };

  const close = () => {
    const target = current === null ? null : shotThumb(thumbnails?.current ?? null, current.thumbUrl);
    const to = target === null ? null : visibleShotRect(target);
    const source = to === null ? null : displayed();
    if (current !== null && target !== null && to !== null && source !== null) {
      setFlight({ kind: "close", url: current.thumbUrl, from: source.from, to, picture: source.picture, hidden: [source.image, target] });
    } else clearFlight();
    onClose();
  };

  const back = () => {
    if (current === null) return;
    const target = shotThumb(grid.current, current.thumbUrl);
    const visible = target !== null && visibleShotRect(target) !== null;
    const source = visible ? displayed() : null;
    pendingReturn.current = source === null ? null : { from: source.from, picture: source.picture, url: current.thumbUrl };
    setGridOpened(true);
    setOrigin(null);
    clearFlight();
    setMode({ kind: "grid", focus: { fileName: current.fileName, align: visible ? "auto" : "center" } });
  };

  useLayoutEffect(() => {
    if (viewing || pendingReturn.current === null) return;
    const source = pendingReturn.current;
    pendingReturn.current = null;
    const target = shotThumb(grid.current, source.url);
    const to = target === null ? null : visibleShotRect(target);
    if (target !== null && to !== null) setFlight({ ...source, kind: "back", to, hidden: [target] });
  }, [viewing]);

  const live = new Set(list.map((s) => s.fileName));
  const chosen = [...selected].filter((name) => live.has(name));

  const trash = async (names: readonly string[]): Promise<boolean> => {
    if (trashing) return false;
    setTrashing(true);
    try {
      const instanceIds = instances.map((i) => i.id);
      const outcome = await run(() => trashScreenshots(instanceId, names, instanceIds), SHOTS_COPY.trashFailed);
      if (!outcome.ok) return false;
      if (outcome.value > 0) actions.toast("info", SHOTS_COPY.trashed(outcome.value));
      return true;
    } finally {
      setTrashing(false);
    }
  };

  const show = (index: number, button?: HTMLButtonElement) => {
    const shot = list[index];
    if (shot === undefined) return;
    setOrigin(button === undefined || reduced ? null : captureShotOrigin(button, shot.thumbUrl));
    clearFlight();
    setMode({ kind: "view", fileName: shot.fileName, index });
  };

  const finishSelecting = () => {
    setPicking(false);
    setSelected(new Set());
  };

  // 批量移走后底栏随多选收起，焦点所在的按钮跟着卸载：焦点交给原位置上留下的那一张，即移走的第一张之后留下的第一张，
  // 之后的都移走了就取它前面那一张。那一行本来就在眼前，不在视口里时才滚
  const trashChosen = async () => {
    const gone = new Set(chosen);
    const first = list.findIndex((s) => gone.has(s.fileName));
    const next = list.slice(first).find((s) => !gone.has(s.fileName)) ?? (first > 0 ? list[first - 1] : undefined);
    if (!(await trash(chosen))) return;
    finishSelecting();
    setMode({ kind: "grid", focus: next === undefined ? null : { fileName: next.fileName, align: "auto" } });
  };

  const total = list.reduce((sum, s) => sum + s.sizeBytes, 0);
  const load = useModuleView(shots);

  const selecting = chosen.length > 0 || (picking && list.length > 0);
  // 列表重读期间先不交焦点：移走之后行要按新列表重新划分，这时交出去的格子会随所在的行重挂，焦点又丢了
  const gridFocus = mode.kind === "grid" && !shots.refreshing ? mode.focus : null;
  return (
    <Modal
      open={open}
      onClose={close}
      size="xl"
      icon="camera"
      title={viewing ? shotMoment(current.takenAt) : SHOTS_COPY.title}
      subtitle={viewing
        ? SHOTS_COPY.detail(currentIndex + 1, list.length, current.size, current.sizeBytes)
        : load.view === "error" ? undefined : load.view !== "ready" ? null : SHOTS_COPY.summary(list.length, total)}
      headActions={!viewing && load.view === "ready" && list.length > 0 ? (
        <Button size="sm" onClick={selecting ? finishSelecting : () => setPicking(true)}>
          <LabelSlot current={selecting ? SHOTS_COPY.finishSelecting : SHOTS_COPY.startSelecting} options={[SHOTS_COPY.startSelecting, SHOTS_COPY.finishSelecting]} />
        </Button>
      ) : undefined}
      padded={false}
      className={styles.modal}
      motionMode="fade"
      requestKey={viewing ? "view" : "grid"}
      overlay={(open || activeFlight !== null) && (
        <div className={styles.flightLayer} aria-hidden="true" inert>
          {activeFlight !== null && <ShotFlight key={activeFlight.kind} data={activeFlight} frameRef={flightFrame} onDone={clearFlight} />}
        </div>
      )}
      footerStart={
        viewing ? (
          <Button variant="ghost" icon="arrow-left" onClick={back}>{SHOTS_COPY.back}</Button>
        ) : selecting ? (
          <>
            <span className={styles.batchCount}>{SHOTS_COPY.selected(chosen.length)}</span>
            <Button variant="ghost" disabled={chosen.length === 0} focusableWhenDisabled onClick={() => setSelected(new Set())}>
              {SHOTS_COPY.clearSelection}
            </Button>
          </>
        ) : undefined
      }
      footer={
        viewing ? (
          <ViewerActions
            fileName={current.fileName}
            trashing={trashing}
            onCopy={() => run(() => copyScreenshot(instanceId, current.fileName), SHOTS_COPY.copyFailed)}
            onReveal={() => void run(() => revealScreenshot(instanceId, current.fileName), ACTION_ERROR.openFolder)}
            onCover={async () => {
              const outcome = await run(() => actions.setScreenshotAsCover(instanceId, current.fileName), ACTION_ERROR.importCoverImage);
              if (outcome.ok) actions.toast("success", SHOTS_COPY.coverSet);
            }}
            onTrash={() => void trash([current.fileName])}
          />
        ) : selecting ? (
          <Button
            variant="danger"
            icon="trash"
            loading={trashing}
            disabled={chosen.length === 0}
            onClick={() => void trashChosen()}
          >
            {SHOTS_COPY.trash}
          </Button>
        ) : undefined
      }
    >
      <div className={styles.content}>
        {viewing && <Viewer root={viewer} shot={current} index={currentIndex} count={list.length} onShow={show} preview={preview} onFrame={openFrom} />}
        {/* 保留虚拟网格的滚动位置与已画出的缩略图，返回时仍有真实的落点。 */}
        {(gridOpened || !viewing) && (
          <motion.div
            ref={grid}
            className={styles.gridPane}
            data-viewing={viewing || undefined}
            inert={viewing || undefined}
            initial={false}
            animate={{ opacity: viewing ? 0 : 1, transition: viewing ? fade.none : fade.in }}
          >
            <Loadable view={loadableView(load.view)} skeleton={<GridSkeleton />} className={styles.gridLoadable} contentClassName={styles.gridLoadable}>
              {() => {
                if (shots.status === "loading") throw new Error("加载门已放行，截图列表却还在加载");
                if (shots.status === "error") return <ModuleError title={SHOTS_COPY.error} error={shots.error} onRetry={shots.reload} />;
                if (shots.data.length === 0) return <EmptyState scene="photo" title={SHOTS_COPY.emptyTitle} body={SHOTS_COPY.emptyBody} />;
                return (
                  <ShotsGrid
                    shots={shots.data}
                    selected={selected}
                    selecting={selecting}
                    focus={gridFocus}
                    onToggle={(name) =>
                      setSelected((prev) => {
                        const next = new Set(prev);
                        if (next.has(name)) next.delete(name);
                        else next.add(name);
                        return next;
                      })
                    }
                    onOpen={show}
                  />
                );
              }}
            </Loadable>
          </motion.div>
        )}
      </div>
    </Modal>
  );
}

// ---------------------------------------------------------------- 网格

function ShotsGrid({
  shots,
  selected,
  selecting,
  focus,
  onToggle,
  onOpen,
}: {
  shots: readonly Screenshot[];
  selected: ReadonlySet<string>;
  selecting: boolean;
  /** 要把焦点交给的那一张（从大图回来时看的那张、批量移走后原位置上留下的那张）：滚到它所在的行，并把焦点交给它。 */
  focus: GridFocus | null;
  onToggle(name: string): void;
  onOpen(index: number, button: HTMLButtonElement): void;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [innerRef, { columns, tileWidth }] = useShotColumns(GRID_MIN_TILE, GRID_MAX_COLUMNS);
  const tileHeight = shotTileHeight(tileWidth);
  const rows = useMemo(() => shotGridRows(groupShotsByDay(shots), columns), [shots, columns]);
  const rowHeight = (row: ShotGridRow) => (row.kind === "day" ? DAY_ROW : tileHeight + SHOT_GAP);
  const focusIndex = focus === null ? -1 : shots.findIndex((s) => s.fileName === focus.fileName);
  const focusRow = focusIndex < 0 ? -1 : rows.findIndex((row) => row.kind === "tiles" && focusIndex >= row.first && focusIndex < row.first + row.shots.length);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => rowHeight(rows[i]),
    getItemKey: (i) => {
      const row = rows[i];
      return row.kind === "day" ? `day:${row.day}` : `tiles:${row.first}`;
    },
    overscan: 5,
  });

  // 列宽一变（窗口缩放、列数跨档）每行的高度跟着变：丢掉按旧高度记下的尺寸
  useLayoutEffect(() => {
    virtualizer.measure();
  }, [virtualizer, tileHeight, columns]);

  // 交出焦点：先把那一张所在的行放进视口，等虚拟列表画出这一行再聚焦。行要等量好滚动容器、滚到位之后的那次渲染才画，
  // 弹窗换内容时按 data-autofocus 做的初始聚焦赶不上它，所以由网格自己来。每个请求只交一次，之后焦点归玩家
  const scrolledFor = useRef<GridFocus | null>(null);
  const focusedFor = useRef<GridFocus | null>(null);
  useLayoutEffect(() => {
    if (focus === null || focusedFor.current === focus || focusRow < 0 || tileWidth <= 1) return;
    if (scrolledFor.current !== focus) {
      scrolledFor.current = focus;
      virtualizer.scrollToIndex(focusRow, { align: focus.align });
    }
    const scroller = scrollRef.current;
    if (scroller === null) throw new Error("截图网格的滚动容器尚未挂载");
    const tile = scroller.querySelector<HTMLElement>(`[${AUTOFOCUS_ATTR}]`);
    if (tile === null) return;
    focusedFor.current = focus;
    tile.focus();
  });

  return (
    <div ref={scrollRef} className={styles.gridScroller}>
      <div ref={innerRef} className={styles.gridInner} data-selecting={selecting || undefined} style={{ height: virtualizer.getTotalSize() }}>
        {virtualizer.getVirtualItems().map((item) => {
          const row = rows[item.index];
          return (
            <div key={item.key} className={styles.gridRow} style={{ height: item.size, transform: `translateY(${item.start}px)` }}>
              {row.kind === "day" ? (
                <div className={styles.dayRow}>
                  <h3 className={styles.dayLabel}>{formatDate(row.day)}</h3>
                  <span className={styles.dayCount}>{SHOTS_COPY.dayCount(row.count)}</span>
                </div>
              ) : (
                <div className={styles.tilesRow}>
                  {row.shots.map((shot, i) => {
                    const moment = shotMoment(shot.takenAt);
                    const on = selected.has(shot.fileName);
                    return (
                      <div key={shot.fileName} className={styles.gridTile} data-selected={on || undefined} style={{ width: tileWidth, height: tileHeight }}>
                        <button
                          type="button"
                          className={styles.tile}
                          aria-label={selecting ? SHOTS_COPY.select(moment) : SHOTS_COPY.open(moment)}
                          aria-pressed={selecting ? on : undefined}
                          data-autofocus={focus !== null && shot.fileName === focus.fileName ? "" : undefined}
                          onClick={(event) => (selecting ? onToggle(shot.fileName) : onOpen(row.first + i, event.currentTarget))}
                        >
                          <ShotThumb url={shot.thumbUrl} width={tileWidth} height={tileHeight} />
                        </button>
                        <Checkbox className={styles.check} checked={on} onChange={() => onToggle(shot.fileName)} ariaLabel={SHOTS_COPY.select(moment)} />
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** 读到之前的占位：一行日期标题加两行缩略图。 */
function GridSkeleton() {
  const [ref, { columns, tileWidth }] = useShotColumns(GRID_MIN_TILE, GRID_MAX_COLUMNS);
  const height = shotTileHeight(tileWidth);
  return (
    <div className={styles.gridScroller}>
      <div ref={ref}>
        <div className={styles.dayRow} style={{ height: DAY_ROW }}>
          <Skeleton shape="block" width={120} height={14} radius="xs" />
        </div>
        <div className={styles.skeletonTiles} style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
          {Array.from({ length: columns * 2 }, (_, i) => (
            <Skeleton key={i} shape="block" width="100%" height={height} radius="sm" />
          ))}
        </div>
      </div>
    </div>
  );
}

// ---------------------------------------------------------------- 大图

/** 元素内容区的尺寸，随它缩放更新；挂载时在布局效应里先量一次。 */
function useBoxSize(ref: RefObject<HTMLElement | null>): { width: number; height: number } | null {
  const [box, setBox] = useState<{ width: number; height: number } | null>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === null) throw new Error("大图的舞台尚未挂载");
    setBox({ width: el.clientWidth, height: el.clientHeight });
    const observer = new ResizeObserver((entries) => {
      for (const entry of entries) setBox({ width: entry.contentRect.width, height: entry.contentRect.height });
    });
    observer.observe(el);
    return () => observer.disconnect();
  }, [ref]);
  return box;
}

function Viewer({ root, shot, index, count, onShow, preview, onFrame }: {
  root: RefObject<HTMLDivElement | null>;
  shot: Screenshot;
  index: number;
  count: number;
  onShow(index: number): void;
  preview?: HTMLCanvasElement;
  onFrame(element: HTMLElement): void;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const box = useBoxSize(stage);
  const hasPrevious = index > 0;
  const hasNext = index < count - 1;

  // 左右方向键前后翻，只听查看区自己：全局按键归外壳管。打开大图时焦点落在查看区上（data-autofocus），点大图也回到这里；
  // 焦点在输入控件里或带修饰键时不管
  const onKeyDown = (event: ReactKeyboardEvent<HTMLDivElement>) => {
    if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const target = event.target;
    if (target instanceof HTMLElement && (target.isContentEditable || target.closest("input, textarea, select") !== null)) return;
    if (event.key === "ArrowLeft" && hasPrevious) onShow(index - 1);
    else if (event.key === "ArrowRight" && hasNext) onShow(index + 1);
    else return;
    event.preventDefault();
  };

  return (
    <motion.div ref={root} className={styles.viewer} tabIndex={-1} data-autofocus="" onKeyDown={onKeyDown}
      initial={{ opacity: 0 }} animate={{ opacity: 1, transition: fade.in }}
    >
      <div ref={stage} className={styles.stage}>
        {box !== null && box.width > 0 && box.height > 0 && (
          <ShotFull key={shot.url} url={shot.url} thumbUrl={shot.thumbUrl} size={shot.size} box={box} failed={SHOTS_COPY.imageFailed} preview={preview} onFrame={onFrame} />
        )}
      </div>
      <span className={styles.navPrevious}>
        <IconButton icon="chevron-left" label={SHOTS_COPY.previous} variant="secondary" disabled={!hasPrevious} focusableWhenDisabled onClick={() => onShow(index - 1)} />
      </span>
      <span className={styles.navNext}>
        <IconButton icon="chevron-right" label={SHOTS_COPY.next} variant="secondary" disabled={!hasNext} focusableWhenDisabled onClick={() => onShow(index + 1)} />
      </span>
    </motion.div>
  );
}

/** 大图底栏的动作。「已复制」只记在复制的那一张上，翻到别的就复原；不靠重挂复原，移走一张后焦点还留在按钮上。 */
function ViewerActions({
  fileName,
  trashing,
  onCopy,
  onReveal,
  onCover,
  onTrash,
}: {
  fileName: string;
  trashing: boolean;
  onCopy(): Promise<{ ok: boolean }>;
  onReveal(): void;
  onCover(): Promise<void>;
  onTrash(): void;
}) {
  const [copiedFor, setCopiedFor] = useState<string | null>(null);
  const copied = copiedFor === fileName;
  const [covering, setCovering] = useState(false);
  const copying = useRef(false);
  useEffect(() => {
    if (copiedFor === null) return;
    const timer = setTimeout(() => setCopiedFor(null), COPY_FEEDBACK_MS);
    return () => clearTimeout(timer);
  }, [copiedFor]);

  const copy = async () => {
    // 大图解码要一会儿，连点时只复制一次
    if (copying.current) return;
    copying.current = true;
    try {
      const outcome = await onCopy();
      if (outcome.ok) setCopiedFor(fileName);
    } finally {
      copying.current = false;
    }
  };

  const cover = async () => {
    if (covering) return;
    setCovering(true);
    try {
      await onCover();
    } finally {
      setCovering(false);
    }
  };

  return (
    <>
      <Button icon={copied ? "check" : "copy"} onClick={() => void copy()}>
        <LabelSlot current={copied ? SHOTS_COPY.copied : SHOTS_COPY.copy} options={[SHOTS_COPY.copy, SHOTS_COPY.copied]} />
      </Button>
      <Button icon="folder-open" onClick={onReveal}>
        {SHOTS_COPY.reveal}
      </Button>
      <Button icon="image" loading={covering} onClick={() => void cover()}>
        {SHOTS_COPY.setAsCover}
      </Button>
      <Button variant="danger" icon="trash" loading={trashing} onClick={onTrash}>
        {SHOTS_COPY.trash}
      </Button>
    </>
  );
}
