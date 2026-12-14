// 截图窗口：全部截图按日期分组、新的在前，可多选后一起移至回收站；点一张换成大图，可前后翻，能复制、打开所在文件夹、
// 设为卡面背景、移至回收站。网格与大图是同一个弹窗换内容，不叠第二个弹窗。
// 网格是虚拟列表：截图成百上千张时只画视口附近的几行，缩略图也只取视口附近的。

import { useVirtualizer } from "@tanstack/react-virtual";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import { formatDate } from "../../domain/format";
import { COPY_FEEDBACK_MS } from "../../domain/limits";
import { groupShotsByDay, SHOT_GAP, shotGridRows, shotTileHeight, type ShotGridRow } from "../../domain/screenshots";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import { copyScreenshot, revealScreenshot, trashScreenshots, useScreenshots, type Screenshot } from "../../state/screenshots";
import { Button } from "../../ui/Button";
import { Checkbox } from "../../ui/Checkbox";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { LabelSlot } from "../../ui/LabelSlot";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { loadableView, ModuleError, useModuleView } from "./parts";
import { ShotFull, ShotThumb, useShotColumns } from "./ShotImage";
import { SHOTS_COPY, shotMoment } from "./shots-copy";
import styles from "./shots.module.css";

/** 打开时先看网格，还是直接看某一张。 */
export type ShotsModalStart = { kind: "grid" } | { kind: "view"; fileName: string };

/** 网格里的缩略图不窄于这个宽度，一行至多这么多张。 */
const GRID_MIN_TILE = 180;
const GRID_MAX_COLUMNS = 6;
/** 日期标题那一行的高度（px），与样式里 .dayRow 的高度一致。 */
const DAY_ROW = 44;

type Mode = { kind: "grid"; focus: string | null } | { kind: "view"; fileName: string; index: number };

export function ShotsModal({
  instanceId,
  queryId,
  start,
  open,
  onClose,
}: {
  instanceId: string;
  queryId: string | null;
  start: ShotsModalStart;
  open: boolean;
  onClose(): void;
}) {
  const shots = useScreenshots(queryId);
  const list = shots.status === "ready" ? shots.data : [];
  const [mode, setMode] = useState<Mode>(() =>
    start.kind === "grid" ? { kind: "grid", focus: null } : { kind: "view", fileName: start.fileName, index: Math.max(0, list.findIndex((s) => s.fileName === start.fileName)) },
  );
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [trashing, setTrashing] = useState(false);
  const run = useRunner();
  const actions = useLauncherActions();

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

  const live = new Set(list.map((s) => s.fileName));
  const chosen = [...selected].filter((name) => live.has(name));

  const trash = async (names: readonly string[]): Promise<boolean> => {
    if (trashing) return false;
    setTrashing(true);
    try {
      const outcome = await run(() => trashScreenshots(instanceId, names), SHOTS_COPY.trashFailed);
      if (!outcome.ok) return false;
      if (outcome.value > 0) actions.toast("info", SHOTS_COPY.trashed(outcome.value));
      return true;
    } finally {
      setTrashing(false);
    }
  };

  const show = (index: number) => {
    const shot = list[index];
    if (shot !== undefined) setMode({ kind: "view", fileName: shot.fileName, index });
  };

  const total = list.reduce((sum, s) => sum + s.sizeBytes, 0);
  const load = useModuleView(shots);

  if (viewing) {
    return (
      <Modal
        open={open}
        onClose={onClose}
        size="xl"
        icon="camera"
        title={shotMoment(current.takenAt)}
        subtitle={SHOTS_COPY.detail(currentIndex + 1, list.length, current.size, current.sizeBytes)}
        padded={false}
        className={styles.modal}
        layoutKey="view"
        requestKey="view"
        footerStart={
          <Button variant="ghost" icon="arrow-left" onClick={() => setMode({ kind: "grid", focus: current.fileName })}>
            {SHOTS_COPY.back}
          </Button>
        }
        footer={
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
        }
      >
        <Viewer shot={current} index={currentIndex} count={list.length} active={open} onShow={show} />
      </Modal>
    );
  }

  const selecting = chosen.length > 0;
  return (
    <Modal
      open={open}
      onClose={onClose}
      size="xl"
      icon="camera"
      title={SHOTS_COPY.title}
      subtitle={load.view === "error" ? undefined : load.view !== "ready" ? null : SHOTS_COPY.summary(list.length, total)}
      padded={false}
      className={styles.modal}
      layoutKey={selecting ? "selecting" : "grid"}
      requestKey="grid"
      footerStart={
        selecting ? (
          <>
            <span className={styles.batchCount}>{SHOTS_COPY.selected(chosen.length)}</span>
            <Button variant="ghost" onClick={() => setSelected(new Set())}>
              {SHOTS_COPY.clearSelection}
            </Button>
          </>
        ) : undefined
      }
      footer={
        selecting ? (
          <Button
            variant="danger"
            icon="trash"
            loading={trashing}
            onClick={() =>
              void trash(chosen).then((done) => {
                if (done) setSelected(new Set());
              })
            }
          >
            {SHOTS_COPY.trash}
          </Button>
        ) : undefined
      }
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
              focus={mode.kind === "grid" ? mode.focus : null}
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
  /** 从大图回来时看的那一张：滚到它所在的行，并把焦点交给它。 */
  focus: string | null;
  onToggle(name: string): void;
  onOpen(index: number): void;
}) {
  const scrollRef = useRef<HTMLDivElement>(null);
  const [innerRef, { columns, tileWidth }] = useShotColumns(GRID_MIN_TILE, GRID_MAX_COLUMNS);
  const tileHeight = shotTileHeight(tileWidth);
  const rows = useMemo(() => shotGridRows(groupShotsByDay(shots), columns), [shots, columns]);
  const rowHeight = (row: ShotGridRow) => (row.kind === "day" ? DAY_ROW : tileHeight + SHOT_GAP);
  const focusIndex = focus === null ? -1 : shots.findIndex((s) => s.fileName === focus);
  const focusRow = focusIndex < 0 ? -1 : rows.findIndex((row) => row.kind === "tiles" && focusIndex >= row.first && focusIndex < row.first + row.shots.length);

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: (i) => rowHeight(rows[i]),
    getItemKey: (i) => {
      const row = rows[i];
      return row.kind === "day" ? `day:${row.day}` : `tiles:${row.first}`;
    },
    overscan: 3,
  });

  // 列宽一变（窗口缩放、列数跨档）每行的高度跟着变：丢掉按旧高度记下的尺寸
  useLayoutEffect(() => {
    virtualizer.measure();
  }, [virtualizer, tileHeight, columns]);

  // 从大图回来：那一张所在的行放到视口里（在可见范围内就不动）
  const scrolledTo = useRef(false);
  useLayoutEffect(() => {
    if (scrolledTo.current || focusRow < 0 || tileWidth <= 1) return;
    scrolledTo.current = true;
    virtualizer.scrollToIndex(focusRow, { align: "center" });
  }, [virtualizer, focusRow, tileWidth]);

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
                          data-autofocus={shot.fileName === focus ? "" : undefined}
                          onClick={() => (selecting ? onToggle(shot.fileName) : onOpen(row.first + i))}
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

function Viewer({ shot, index, count, active, onShow }: { shot: Screenshot; index: number; count: number; active: boolean; onShow(index: number): void }) {
  const stage = useRef<HTMLDivElement>(null);
  const box = useBoxSize(stage);
  const hasPrevious = index > 0;
  const hasNext = index < count - 1;

  // 左右方向键前后翻；焦点在输入控件里或带修饰键时不管
  useEffect(() => {
    if (!active) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.defaultPrevented || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
      const target = event.target;
      if (target instanceof HTMLElement && (target.isContentEditable || target.closest("input, textarea, select") !== null)) return;
      if (event.key === "ArrowLeft" && hasPrevious) onShow(index - 1);
      else if (event.key === "ArrowRight" && hasNext) onShow(index + 1);
      else return;
      event.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [active, index, hasPrevious, hasNext, onShow]);

  return (
    <div className={styles.viewer}>
      <div ref={stage} className={styles.stage}>
        {box !== null && box.width > 0 && box.height > 0 && (
          <ShotFull key={shot.fileName} url={shot.url} thumbUrl={shot.thumbUrl} size={shot.size} box={box} failed={SHOTS_COPY.imageFailed} />
        )}
      </div>
      <span className={styles.navPrevious}>
        <IconButton icon="chevron-left" label={SHOTS_COPY.previous} variant="secondary" disabled={!hasPrevious} focusableWhenDisabled onClick={() => onShow(index - 1)} />
      </span>
      <span className={styles.navNext}>
        <IconButton icon="chevron-right" label={SHOTS_COPY.next} variant="secondary" disabled={!hasNext} focusableWhenDisabled onClick={() => onShow(index + 1)} />
      </span>
    </div>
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
