import { useVirtualizer } from "@tanstack/react-virtual";
import { AnimatePresence } from "framer-motion";
import { useEffect, useId, useLayoutEffect, useMemo, useState } from "react";
import { clock, formatBytes, formatDate } from "../../domain/format";
import {
  globalShotGridRows,
  groupGlobalShotsByDay,
  SHOT_GAP,
  shotTileHeight,
  type GlobalScreenshot,
  type GlobalShotGridRow,
} from "../../domain/screenshots";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import {
  copyGlobalScreenshot,
  revealGlobalScreenshot,
  trashGlobalScreenshots,
  useGlobalScreenshots,
} from "../../state/queries/resource-hub";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { Checkbox } from "../../ui/Checkbox";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Popover } from "../../ui/Popover";
import { Select, type SelectOption } from "../../ui/Select";
import { SettingRow } from "../../ui/SettingRow";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Toggle } from "../../ui/Toggle";
import { ShotFull, ShotThumb, useShotColumns } from "../instance/ShotImage";
import { GLOBAL_SHOTS_COPY, RESOURCES_PAGE_COPY } from "./copy";
import styles from "./resources.module.css";
import { UnreadableNotice } from "./UnreadableNotice";

const FILTER_ALL = "__all__";
const FILTER_SHARED = "__shared__";
const VIEWER_BOX = { width: 880, height: 495 } as const;

function shotOwnerLabel(shot: GlobalScreenshot): string {
  if (shot.shared && shot.instanceIds.length === 0) return GLOBAL_SHOTS_COPY.sharedBadge;
  if (shot.instanceIds.length === 0) return GLOBAL_SHOTS_COPY.sharedBadge;
  if (shot.instanceIds.length === 1) return shot.instanceIds[0];
  return GLOBAL_SHOTS_COPY.moreInstances(shot.instanceIds[0], shot.instanceIds.length - 1);
}

function primaryInstanceId(shot: GlobalScreenshot): string | null {
  return shot.shared && shot.instanceIds.length === 0 ? null : (shot.instanceIds[0] ?? null);
}

function ShotsSkeleton() {
  return (
    <div className={styles.shotSkeletonGrid}>
      {Array.from({ length: 6 }, (_, i) => (
        <Skeleton key={i} shape="block" width="100%" height={156} radius="md" />
      ))}
    </div>
  );
}

export function ScreenshotsTab() {
  const shotsQuery = useGlobalScreenshots();
  const gate = useLoadingGate(shotsQuery.status === "loading");
  const instances = useLauncherSelector((s) => s.instances);
  const sharedScreenshots = useLauncherSelector((s) => s.settings?.sharedScreenshots ?? false);
  const settingsLoaded = useLauncherSelector((s) => s.settings !== null);
  const actions = useLauncherActions();
  const { confirm } = useShell();
  const { go } = useNav();
  const run = useRunner();
  const stackFlow = useReflow<HTMLDivElement>();

  const [sourceFilter, setSourceFilter] = useState<string>(FILTER_ALL);
  const [selectMode, setSelectMode] = useState(false);
  const [selectedKeys, setSelectedKeys] = useState<ReadonlySet<string>>(() => new Set());
  const [viewerKey, setViewerKey] = useState<string | null>(null);
  const [togglingShared, setTogglingShared] = useState(false);
  const [sharedAnchor, setSharedAnchor] = useState<HTMLElement | null>(null);
  const sharedPanelId = useId();

  const allShots = shotsQuery.status === "ready" ? shotsQuery.data.items : [];

  const filterOptions = useMemo((): SelectOption<string>[] => {
    const instanceNames = new Set<string>();
    for (const inst of instances) {
      if (!inst.placeholder) instanceNames.add(inst.id);
    }
    for (const shot of allShots) {
      for (const id of shot.instanceIds) instanceNames.add(id);
    }
    const sortedIds = [...instanceNames].sort((a, b) => a.localeCompare(b));
    return [
      { value: FILTER_ALL, label: GLOBAL_SHOTS_COPY.filterAll },
      { value: FILTER_SHARED, label: GLOBAL_SHOTS_COPY.filterShared },
      ...sortedIds.map((id) => ({ value: `inst:${id}`, label: id })),
    ];
  }, [allShots, instances]);

  const effectiveFilter = filterOptions.some((o) => o.value === sourceFilter) ? sourceFilter : FILTER_ALL;

  const visibleShots = useMemo(() => {
    if (effectiveFilter === FILTER_ALL) return allShots;
    if (effectiveFilter === FILTER_SHARED) return allShots.filter((s) => s.shared);
    const id = effectiveFilter.slice("inst:".length);
    return allShots.filter((s) => s.instanceIds.includes(id));
  }, [allShots, effectiveFilter]);

  const days = useMemo(() => groupGlobalShotsByDay(visibleShots), [visibleShots]);
  const totalBytes = useMemo(() => visibleShots.reduce((sum, s) => sum + s.sizeBytes, 0), [visibleShots]);

  const activeSelected = useMemo(() => {
    const visibleSet = new Set(visibleShots.map((s) => s.key));
    const kept = new Set<string>();
    for (const k of selectedKeys) {
      if (visibleSet.has(k)) kept.add(k);
    }
    return kept;
  }, [selectedKeys, visibleShots]);

  const viewerIndex = viewerKey === null ? -1 : visibleShots.findIndex((s) => s.key === viewerKey);
  const viewingShot = viewerIndex >= 0 ? visibleShots[viewerIndex] : null;

  useEffect(() => {
    if (viewingShot === null) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.altKey || e.ctrlKey || e.metaKey || e.shiftKey) return;
      if (e.key === "ArrowLeft" && viewerIndex > 0) {
        e.preventDefault();
        setViewerKey(visibleShots[viewerIndex - 1].key);
      } else if (e.key === "ArrowRight" && viewerIndex < visibleShots.length - 1) {
        e.preventDefault();
        setViewerKey(visibleShots[viewerIndex + 1].key);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [viewingShot, viewerIndex, visibleShots]);

  const onToggleShared = async (next: boolean) => {
    // 归并在实例下次启动时才发生，且关掉开关不会还原，只有打开这一步能提醒到
    if (next) {
      // 浮层的层级在弹窗之上，留着会压在确认框与遮罩上面
      setSharedAnchor(null);
      const ok = await confirm({
        title: GLOBAL_SHOTS_COPY.sharedConfirmTitle,
        body: GLOBAL_SHOTS_COPY.sharedConfirmBody,
        confirmLabel: GLOBAL_SHOTS_COPY.sharedConfirmAction,
        tone: "primary",
      });
      if (!ok) return;
    }
    setTogglingShared(true);
    await run(() => actions.updateSettings({ sharedScreenshots: next }), GLOBAL_SHOTS_COPY.sharedToggleError);
    setTogglingShared(false);
  };

  const toggleShotSelected = (key: string) => {
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });
  };

  const onCopyShot = async (shot: GlobalScreenshot) => {
    const res = await run(() => copyGlobalScreenshot(primaryInstanceId(shot), shot.fileName), GLOBAL_SHOTS_COPY.copyFailed);
    if (res.ok) actions.toast("success", GLOBAL_SHOTS_COPY.copied);
  };

  const onRevealShot = async (shot: GlobalScreenshot) => {
    await run(() => revealGlobalScreenshot(primaryInstanceId(shot), shot.fileName), GLOBAL_SHOTS_COPY.revealFailed);
  };

  const onTrashShots = async (targets: readonly GlobalScreenshot[]) => {
    if (targets.length === 0) return;
    const ok = await confirm({
      title: GLOBAL_SHOTS_COPY.trashConfirmTitle(targets.length),
      body: GLOBAL_SHOTS_COPY.trashConfirmBody,
      confirmLabel: GLOBAL_SHOTS_COPY.trashConfirmAction,
      tone: "danger",
    });
    if (!ok) return;
    const payload = targets.map((s) => ({ instance_id: primaryInstanceId(s), file_name: s.fileName }));
    const viewers = targets.flatMap((s) => s.instanceIds);
    const res = await run(() => trashGlobalScreenshots(payload, viewers), GLOBAL_SHOTS_COPY.trashFailed);
    if (!res.ok) return;
    actions.toast("success", GLOBAL_SHOTS_COPY.trashed(res.value));
    if (viewingShot !== null && targets.some((t) => t.key === viewingShot.key)) {
      const nextCandidate = visibleShots[viewerIndex + 1] ?? visibleShots[viewerIndex - 1] ?? null;
      setViewerKey(nextCandidate === null ? null : nextCandidate.key);
    }
    setSelectedKeys((prev) => {
      const next = new Set(prev);
      for (const t of targets) next.delete(t.key);
      return next;
    });
  };

  return (
    <div ref={stackFlow} className={styles.stack}>
      <div className={styles.toolbar}>
        <div className={styles.toolbarLeft}>
          <Select<string>
            size="sm"
            className={styles.filterSelect}
            ariaLabel={GLOBAL_SHOTS_COPY.filterLabel}
            value={effectiveFilter}
            options={filterOptions}
            onChange={setSourceFilter}
          />
          {shotsQuery.status === "ready" && (
            <span className={styles.summaryText}>
              {selectMode && activeSelected.size > 0
                ? GLOBAL_SHOTS_COPY.selectedCount(activeSelected.size)
                : GLOBAL_SHOTS_COPY.summary(visibleShots.length, totalBytes)}
            </span>
          )}
        </div>
        <div className={styles.toolbarRight}>
          {selectMode ? (
            <>
              <Button
                size="sm"
                variant="ghost"
                disabled={visibleShots.length === 0}
                onClick={() =>
                  setSelectedKeys(
                    activeSelected.size === visibleShots.length ? new Set() : new Set(visibleShots.map((s) => s.key)),
                  )
                }
              >
                {activeSelected.size === visibleShots.length && visibleShots.length > 0
                  ? GLOBAL_SHOTS_COPY.clearSelection
                  : GLOBAL_SHOTS_COPY.selectAll}
              </Button>
              <Button
                size="sm"
                variant="danger"
                icon="trash"
                disabled={activeSelected.size === 0}
                onClick={() => void onTrashShots(visibleShots.filter((s) => activeSelected.has(s.key)))}
              >
                {GLOBAL_SHOTS_COPY.trashSelected(activeSelected.size)}
              </Button>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => {
                  setSelectMode(false);
                  setSelectedKeys(new Set());
                }}
              >
                {GLOBAL_SHOTS_COPY.cancelSelect}
              </Button>
            </>
          ) : (
            <>
              <Button
                size="sm"
                variant="ghost"
                icon="folder"
                aria-haspopup="dialog"
                aria-expanded={sharedAnchor !== null}
                aria-controls={sharedAnchor !== null ? sharedPanelId : undefined}
                onClick={(e) => setSharedAnchor(sharedAnchor === null ? e.currentTarget : null)}
              >
                {sharedScreenshots ? <span className={styles.sharedOn}>{GLOBAL_SHOTS_COPY.sharedButtonOn}</span> : GLOBAL_SHOTS_COPY.sharedButton}
              </Button>
              {visibleShots.length > 0 && (
                <Button size="sm" variant="secondary" onClick={() => setSelectMode(true)}>
                  {GLOBAL_SHOTS_COPY.selectMode}
                </Button>
              )}
              <Button
                size="sm"
                variant="ghost"
                icon="refresh"
                loading={shotsQuery.status === "loading" || shotsQuery.refreshing}
                onClick={() => shotsQuery.reload()}
              >
                {GLOBAL_SHOTS_COPY.refresh}
              </Button>
            </>
          )}
        </div>
      </div>
      <Popover
        open={sharedAnchor !== null}
        anchor={sharedAnchor}
        onClose={() => setSharedAnchor(null)}
        placement="bottom-end"
        id={sharedPanelId}
        aria-label={GLOBAL_SHOTS_COPY.sharedToggleTitle}
        className={styles.sharedPanel}
      >
        <SettingRow title={GLOBAL_SHOTS_COPY.sharedToggleTitle} description={GLOBAL_SHOTS_COPY.sharedToggleDesc}>
          <Toggle
            checked={sharedScreenshots}
            disabled={!settingsLoaded || togglingShared}
            ariaLabel={GLOBAL_SHOTS_COPY.sharedToggleTitle}
            onChange={(next) => void onToggleShared(next)}
          />
        </SettingRow>
      </Popover>

      <UnreadableNotice unreadable={shotsQuery.status === "ready" ? shotsQuery.data.unreadable : []} />

      <Card>
        <Loadable view={gate.view} skeleton={<ShotsSkeleton />}>
          {() => {
            if (shotsQuery.status === "error") {
              return (
                <Callout
                  tone="danger"
                  announce
                  action={
                    <Button size="sm" variant="ghost" onClick={() => shotsQuery.reload()}>
                      {RESOURCES_PAGE_COPY.retry}
                    </Button>
                  }
                >
                  <div className={styles.errorBody}>
                    <span className={styles.errorTitle}>{GLOBAL_SHOTS_COPY.readFailed}</span>
                    <span className={styles.errorDetail}>{errorText(shotsQuery.error)}</span>
                  </div>
                </Callout>
              );
            }
            if (allShots.length === 0) {
              return <EmptyState scene="photo" title={GLOBAL_SHOTS_COPY.emptyTitle} body={GLOBAL_SHOTS_COPY.emptyBody} />;
            }
            if (visibleShots.length === 0) {
              return (
                <EmptyState
                  scene="search"
                  title={GLOBAL_SHOTS_COPY.filteredEmptyTitle}
                  body={GLOBAL_SHOTS_COPY.filteredEmptyBody}
                  action={
                    <Button size="sm" variant="secondary" onClick={() => setSourceFilter(FILTER_ALL)}>
                      {GLOBAL_SHOTS_COPY.showAllSources}
                    </Button>
                  }
                />
              );
            }
            return (
              <ShotGallery
                days={days}
                selectMode={selectMode}
                selectedKeys={activeSelected}
                onToggleSelect={toggleShotSelected}
                onOpen={(shot) => setViewerKey(shot.key)}
                onCopy={(shot) => void onCopyShot(shot)}
                onReveal={(shot) => void onRevealShot(shot)}
                onTrash={(shot) => void onTrashShots([shot])}
              />
            );
          }}
        </Loadable>
      </Card>

      <AnimatePresence>
        {viewingShot !== null && (
          <Modal
            key="shot-viewer"
            open
            size="xl"
            title={viewingShot.fileName}
            icon="image"
            onClose={() => setViewerKey(null)}
            footer={
              <div className={styles.viewerFooter}>
                <div className={styles.viewerFooterGroup}>
                  {viewingShot.instanceIds.map((id) => (
                    <Button
                      key={id}
                      size="sm"
                      variant="ghost"
                      icon="arrow-right"
                      onClick={() => {
                        setViewerKey(null);
                        go({ page: "instance", id, tab: "overview" });
                      }}
                    >
                      {GLOBAL_SHOTS_COPY.openInstance(id)}
                    </Button>
                  ))}
                </div>
                <div className={styles.viewerFooterGroup}>
                  <Button size="sm" variant="secondary" icon="copy" onClick={() => void onCopyShot(viewingShot)}>
                    {GLOBAL_SHOTS_COPY.copy}
                  </Button>
                  <Button size="sm" variant="secondary" icon="folder" onClick={() => void onRevealShot(viewingShot)}>
                    {GLOBAL_SHOTS_COPY.reveal}
                  </Button>
                  <Button size="sm" variant="danger" icon="trash" onClick={() => void onTrashShots([viewingShot])}>
                    {GLOBAL_SHOTS_COPY.trash}
                  </Button>
                </div>
              </div>
            }
          >
            <div className={styles.viewerStage} aria-label={GLOBAL_SHOTS_COPY.viewerLabel(viewingShot.fileName)}>
              <ShotFull
                key={viewingShot.key}
                url={viewingShot.url}
                thumbUrl={viewingShot.thumbUrl}
                size={viewingShot.size}
                box={VIEWER_BOX}
                failed={GLOBAL_SHOTS_COPY.loadImageFailed}
              />
              {viewerIndex > 0 && (
                <span className={styles.viewerNavPrev}>
                  <IconButton
                    icon="chevron-left"
                    label={GLOBAL_SHOTS_COPY.prevShot}
                    onClick={() => setViewerKey(visibleShots[viewerIndex - 1].key)}
                  />
                </span>
              )}
              {viewerIndex < visibleShots.length - 1 && (
                <span className={styles.viewerNavNext}>
                  <IconButton
                    icon="chevron-right"
                    label={GLOBAL_SHOTS_COPY.nextShot}
                    onClick={() => setViewerKey(visibleShots[viewerIndex + 1].key)}
                  />
                </span>
              )}
            </div>
            <div className={styles.viewerMetaRow}>
              <div className={styles.viewerFacts}>
                <span>{`${formatDate(viewingShot.takenAt)} ${clock(viewingShot.takenAt)}`}</span>
                {viewingShot.size !== null && (
                  <span>{GLOBAL_SHOTS_COPY.dimensions(viewingShot.size.width, viewingShot.size.height)}</span>
                )}
                <span>{formatBytes(viewingShot.sizeBytes)}</span>
              </div>
              <div className={styles.viewerOwners}>
                {viewingShot.shared && (
                  <Tag size="sm" tone="accent">
                    {GLOBAL_SHOTS_COPY.sharedBadge}
                  </Tag>
                )}
                {viewingShot.instanceIds.map((id) => (
                  <Tag key={id} size="sm">
                    {id}
                  </Tag>
                ))}
              </div>
            </div>
          </Modal>
        )}
      </AnimatePresence>
    </div>
  );
}

const DAY_FIRST_ROW_HEIGHT = 32;
const DAY_NEXT_ROW_HEIGHT = 44;

function ShotGallery({
  days,
  selectMode,
  selectedKeys,
  onToggleSelect,
  onOpen,
  onCopy,
  onReveal,
  onTrash,
}: {
  days: ReturnType<typeof groupGlobalShotsByDay>;
  selectMode: boolean;
  selectedKeys: ReadonlySet<string>;
  onToggleSelect: (key: string) => void;
  onOpen: (shot: GlobalScreenshot) => void;
  onCopy: (shot: GlobalScreenshot) => void;
  onReveal: (shot: GlobalScreenshot) => void;
  onTrash: (shot: GlobalScreenshot) => void;
}) {
  const [containerRef, { columns, tileWidth }] = useShotColumns(230, 4);
  const tileHeight = shotTileHeight(tileWidth);
  const rows = useMemo(() => globalShotGridRows(days, columns), [days, columns]);

  const [scroller, setScroller] = useState<HTMLElement | null>(null);
  const [scrollMargin, setScrollMargin] = useState(0);

  useLayoutEffect(() => {
    const el = containerRef.current;
    if (el === null) return;
    const host = el.closest<HTMLElement>("[data-sk-focus-fallback]");
    setScroller(host);
    if (host === null) return;
    const syncMargin = () => {
      const next = el.getBoundingClientRect().top - host.getBoundingClientRect().top + host.scrollTop;
      setScrollMargin((prev) => (Math.abs(prev - next) < 1 ? prev : next));
    };
    syncMargin();
    const observer = new ResizeObserver(syncMargin);
    observer.observe(host);
    if (el.parentElement !== null) observer.observe(el.parentElement);
    return () => observer.disconnect();
  }, [containerRef]);

  const rowHeight = (row: GlobalShotGridRow) =>
    row.kind === "day" ? (row.firstDay ? DAY_FIRST_ROW_HEIGHT : DAY_NEXT_ROW_HEIGHT) : tileHeight + SHOT_GAP;

  const virtualEnabled = scroller !== null && scroller.clientHeight > 0 && tileWidth > 1;

  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scroller,
    estimateSize: (i) => rowHeight(rows[i]),
    getItemKey: (i) => rows[i].key,
    scrollMargin,
    overscan: 5,
    enabled: virtualEnabled,
  });

  useLayoutEffect(() => {
    if (virtualEnabled) virtualizer.measure();
  }, [virtualizer, virtualEnabled, tileHeight, columns, scrollMargin]);

  const renderRowBody = (row: GlobalShotGridRow) => {
    if (row.kind === "day") {
      return (
        <div className={styles.dayHeader} data-next-day={!row.firstDay || undefined}>
          <h3 className={styles.dayTitle}>{formatDate(row.day)}</h3>
          <span className={styles.dayCount}>{GLOBAL_SHOTS_COPY.dayCount(row.count)}</span>
        </div>
      );
    }
    return (
      <div className={styles.shotRow}>
        {row.shots.map((shot) => {
          const selected = selectedKeys.has(shot.key);
          const owner = shotOwnerLabel(shot);
          return (
            <div
              key={shot.key}
              className={styles.shotCard}
              data-selected={(selectMode && selected) || undefined}
              style={tileWidth > 1 ? { width: tileWidth, height: tileHeight } : undefined}
            >
              <button
                type="button"
                className={styles.shotHit}
                aria-label={GLOBAL_SHOTS_COPY.cardLabel(shot.fileName, owner)}
                onClick={() => (selectMode ? onToggleSelect(shot.key) : onOpen(shot))}
              >
                <ShotThumb url={shot.thumbUrl} width={tileWidth} height={tileHeight} />
                <div className={styles.shotOverlay}>
                  <div className={styles.shotMeta}>
                    <span className={styles.shotOwner}>{owner}</span>
                    <span className={styles.shotName}>{shot.fileName}</span>
                  </div>
                  {/* 没有归属实例时左侧已经写着「共用」 */}
                  {shot.shared && shot.instanceIds.length > 0 && (
                    <Tag size="sm" className={styles.shotShared}>
                      {GLOBAL_SHOTS_COPY.sharedBadge}
                    </Tag>
                  )}
                </div>
              </button>
              {selectMode ? (
                <span className={styles.shotCheckWrap}>
                  <Checkbox
                    checked={selected}
                    ariaLabel={GLOBAL_SHOTS_COPY.selectShotLabel(shot.fileName)}
                    onChange={() => onToggleSelect(shot.key)}
                  />
                </span>
              ) : (
                <div className={styles.shotQuickActions}>
                  <IconButton icon="copy" size="sm" label={GLOBAL_SHOTS_COPY.copy} onClick={() => onCopy(shot)} />
                  <IconButton icon="folder" size="sm" label={GLOBAL_SHOTS_COPY.reveal} onClick={() => onReveal(shot)} />
                  <IconButton icon="trash" size="sm" label={GLOBAL_SHOTS_COPY.trash} onClick={() => onTrash(shot)} />
                </div>
              )}
            </div>
          );
        })}
      </div>
    );
  };

  if (!virtualEnabled) {
    return (
      <div ref={containerRef} className={styles.timeline}>
        {rows.map((row) => (
          <div key={row.key}>{renderRowBody(row)}</div>
        ))}
      </div>
    );
  }

  return (
    <div ref={containerRef} className={styles.virtualTimeline} style={{ height: virtualizer.getTotalSize() }}>
      {virtualizer.getVirtualItems().map((item) => {
        const row = rows[item.index];
        return (
          <div
            key={item.key}
            className={styles.virtualRow}
            style={{
              height: item.size,
              transform: `translateY(${item.start - virtualizer.options.scrollMargin}px)`,
            }}
          >
            {renderRowBody(row)}
          </div>
        );
      })}
    </div>
  );
}
