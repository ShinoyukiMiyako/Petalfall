// 概览的截图卡：一行最近的缩略图，卡头有「查看全部」与打开截图文件夹。点缩略图直接看那一张的大图，
// 「查看全部」打开按日期分组的截图窗口；两处是同一个窗口。

import { useReducedMotionConfig } from "framer-motion";
import { useCallback, useRef, useState, type RefObject } from "react";
import { shotTileHeight } from "../../domain/screenshots";
import { useScreenshots, type Screenshot } from "../../state/screenshots";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { EmptyState } from "../../ui/EmptyState";
import { Loadable } from "../../ui/Loadable";
import { Skeleton } from "../../ui/Skeleton";
import type { InstanceOps } from "./ops";
import { FolderButton, loadableView, ModuleError, SlowHint, useModuleView } from "./parts";
import { ShotThumb, useShotColumns } from "./ShotImage";
import { captureShotOrigin } from "./ShotFlight";
import { ShotsModal, type ShotsModalStart } from "./ShotsModal";
import { SHOTS_COPY, shotMoment } from "./shots-copy";
import styles from "./shots.module.css";

/** 卡片里的缩略图不窄于这个宽度，至多这么多张。 */
const CARD_MIN_TILE = 168;
const CARD_MAX_TILES = 6;

export function ShotsCard({ instanceId, queryId, ops }: { instanceId: string; queryId: string | null; ops: InstanceOps }) {
  const shots = useScreenshots(queryId);
  const load = useModuleView(shots);
  const thumbnails = useRef<HTMLDivElement>(null);
  const reduced = useReducedMotionConfig() === true;
  // 窗口关上后仍记着打开时的那一份：退场动画期间内容不变
  const [modal, setModal] = useState<{ start: ShotsModalStart; open: boolean; key: number } | null>(null);
  const openModal = (start: ShotsModalStart) => setModal((m) => ({ start, open: true, key: m === null ? 0 : m.key + 1 }));
  const list = shots.status === "ready" ? shots.data : [];
  // 一张截图都没有时正文已经写明，卡头不留副标题
  const subtitle = load.view === "error" ? undefined : load.view !== "ready" ? null : list.length > 0 ? SHOTS_COPY.count(list.length) : undefined;

  return (
    <Card>
      <CardHeader
        icon="camera"
        title={SHOTS_COPY.title}
        subtitle={subtitle}
        actions={
          <>
            {list.length > 0 && (
              <Button variant="ghost" size="sm" iconRight="chevron-right" onClick={() => openModal({ kind: "grid" })}>
                {SHOTS_COPY.viewAll}
              </Button>
            )}
            <FolderButton ops={ops} target="screenshots" label={SHOTS_COPY.openFolder} size="sm" />
          </>
        }
      />
      <Loadable view={loadableView(load.view)} skeleton={<ShotsRowSkeleton />}>
        {() => {
          if (shots.status === "loading") throw new Error("加载门已放行，截图列表却还在加载");
          if (shots.status === "error") return <ModuleError title={SHOTS_COPY.error} error={shots.error} onRetry={shots.reload} />;
          if (shots.data.length === 0) return <EmptyState compact scene="photo" title={SHOTS_COPY.emptyTitle} body={SHOTS_COPY.emptyBody} />;
          return (
            <ShotsRow
              shots={shots.data}
              thumbnails={thumbnails}
              onOpen={(shot, button) => openModal({
                kind: "view",
                fileName: shot.fileName,
                origin: reduced ? null : captureShotOrigin(button, shot.thumbUrl),
              })}
            />
          );
        }}
      </Loadable>
      <SlowHint slow={load.slow} />
      {modal !== null && (
        <ShotsModal
          key={modal.key}
          instanceId={instanceId}
          queryId={queryId}
          start={modal.start}
          open={modal.open}
          thumbnails={thumbnails}
          onClose={() => setModal((m) => (m === null ? m : { ...m, open: false }))}
        />
      )}
    </Card>
  );
}

function ShotsRow({ shots, thumbnails, onOpen }: {
  shots: readonly Screenshot[];
  thumbnails: RefObject<HTMLDivElement | null>;
  onOpen(shot: Screenshot, button: HTMLButtonElement): void;
}) {
  const [ref, { columns, tileWidth }] = useShotColumns(CARD_MIN_TILE, CARD_MAX_TILES);
  const attach = useCallback((el: HTMLDivElement | null) => {
    ref.current = el;
    thumbnails.current = el;
  }, [ref, thumbnails]);
  const height = shotTileHeight(tileWidth);
  return (
    <div ref={attach} className={styles.row} style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
      {shots.slice(0, columns).map((shot) => (
        <button key={shot.fileName} type="button" className={styles.tile} aria-label={SHOTS_COPY.open(shotMoment(shot.takenAt))} onClick={(event) => onOpen(shot, event.currentTarget)}>
          <ShotThumb url={shot.thumbUrl} width={tileWidth} height={height} />
        </button>
      ))}
    </div>
  );
}

/** 读到之前的一行占位：与真实的一行同样的列数与 16:9 的格子。 */
function ShotsRowSkeleton() {
  const [ref, { columns, tileWidth }] = useShotColumns(CARD_MIN_TILE, CARD_MAX_TILES);
  const height = shotTileHeight(tileWidth);
  return (
    <div ref={ref} className={styles.row} style={{ gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))` }}>
      {Array.from({ length: columns }, (_, i) => (
        <Skeleton key={i} shape="block" width="100%" height={height} radius="sm" />
      ))}
    </div>
  );
}
