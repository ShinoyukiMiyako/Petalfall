// 存档里的数据包：概览存档行菜单「数据包…」打开的弹窗。列出包（名称、说明与图标取自包里），启用停用、移至回收站、
// 从本地添加、打开文件夹、检查更新与更新。列表走按需查询缓存（dataPacksKey），挂在实例内容底下：装完数据包、添加或移除后
// 随实例内容失效重取；启用停用只失效这一份列表。更新经发现页同一个安装任务（install_resource）进行。

import { useState } from "react";
import { hueOf } from "../../art/illustrations/seed";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes } from "../../domain/format";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import { useResource, type ResourceResult } from "../../state/resource";
import { dataPacksKey, type DataPackDto, type DataPackUpdateDto, type WorldDataPacksDto } from "../../state/store";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Thumb } from "../../ui/Thumb";
import { Toggle } from "../../ui/Toggle";
import { DATA_PACK_COPY } from "./copy";
import styles from "./instance.module.css";
import type { InstanceOps } from "./ops";
import { ModuleError, SlowHint, useModuleView } from "./parts";
import type { WorldOps, WorldRef } from "./WorldBackupsModal";

const COPY = DATA_PACK_COPY;

export interface DataPacksModalProps {
  inst: InstanceSummary;
  /** 最近一次打开的存档；关上后保留，退场动画期间列表照常显示。换存档时由调用方按存档重挂，上一份的检查结果不带过来。 */
  world: WorldRef;
  open: boolean;
  onClose(): void;
  ops: InstanceOps;
  worldOps: WorldOps;
}

/**
 * 改动存档里的数据包此刻做不了的原因；能做为 undefined。后端以「改动」占住实例、记下正在写存档，游戏开着时 level.dat 会被游戏按内存里的
 * 状态写回去，所以游戏运行中、存档在备份或恢复、实例在安装、移动、改名这些时候都拒绝，与恢复存档挡在同样的地方。
 */
export function dataPackWriteReason(inst: InstanceSummary, ops: InstanceOps, worldOps: WorldOps): string | undefined {
  if (ops.busy || inst.activity === "launching" || inst.activity === "running") return COPY.running;
  return worldOps.restoreReason;
}

function useDataPacks(instanceId: string, world: string): ResourceResult<WorldDataPacksDto> {
  const actions = useLauncherActions();
  return useResource(dataPacksKey(instanceId, world), () => actions.listDataPacks(instanceId, world));
}

export function DataPacksModal({ inst, world, open, onClose, ops, worldOps }: DataPacksModalProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const { pickFiles } = useShell();
  const list = useDataPacks(inst.id, world.dir);
  const view = useModuleView(list);
  const [updates, setUpdates] = useState<readonly DataPackUpdateDto[] | null>(null);
  const [checking, setChecking] = useState(false);
  const writeReason = dataPackWriteReason(inst, ops, worldOps);
  const ready = list.status === "ready" ? list.data : null;

  const shown = view.view === "ready" ? ready : null;
  const subtitle =
    view.view === "error"
      ? undefined
      : shown === null
        ? null
        : shown.packs.length > 0
          ? COPY.modalSubtitle(
              shown.packs.length,
              shown.packs.reduce((sum, p) => sum + p.size_bytes, 0),
            )
          : COPY.modalSubtitleEmpty;

  const add = () => {
    void run(async () => {
      const paths = await pickFiles("datapack");
      if (paths === null) return;
      const names = await actions.addDataPacks(inst.id, world.dir, paths);
      for (const name of names) actions.toast("success", COPY.added(name));
    }, COPY.error.add);
  };

  const check = async () => {
    setChecking(true);
    const outcome = await run(() => actions.checkDataPackUpdates(inst.id, world.dir), COPY.error.check);
    setChecking(false);
    if (!outcome.ok) return;
    setUpdates(outcome.value);
    if (outcome.value.length === 0) actions.toast("info", COPY.noUpdates);
  };

  const footer = (
    <>
      <Button variant="ghost" icon="folder" disabledReason={ops.folderReason("world_datapacks")} onClick={() => ops.openFolder("world_datapacks", world.dir)}>
        {COPY.openFolder}
      </Button>
      <Button icon="refresh" loading={checking} disabled={ready === null || ready.packs.length === 0} onClick={() => void check()}>
        {COPY.checkUpdates}
      </Button>
      <Button variant="primary" icon="plus" disabledReason={writeReason} onClick={add}>
        {COPY.add}
      </Button>
    </>
  );

  return (
    <Modal open={open} onClose={onClose} size="md" title={COPY.modalTitle(world.name)} subtitle={subtitle} footer={footer}>
      <PacksBody
        inst={inst}
        world={world}
        list={list}
        view={view}
        updates={updates}
        writeReason={writeReason}
        onQueued={(fileName) => setUpdates((prev) => (prev === null ? prev : prev.filter((u) => u.file_name !== fileName)))}
      />
    </Modal>
  );
}

/** 读取中的占位：典型的 3 行，行高、分隔线与贴边列表的行一致。 */
const SKELETON_ROWS = 3;

function PacksSkeleton() {
  return (
    <div className={styles.backupSkeleton}>
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <div key={i} className={styles.backupSkeletonRow}>
          <Skeleton shape="block" width={40} height={40} radius="sm" />
          <span className={styles.backupSkeletonTitle}>
            <Skeleton shape="text" width="56%" />
          </span>
          <span className={styles.rowActions}>
            <Skeleton shape="block" width={36} height={20} radius="pill" />
            <Skeleton shape="block" width={30} height={30} radius="sm" />
          </span>
        </div>
      ))}
    </div>
  );
}

function PacksBody({
  inst,
  world,
  list,
  view,
  updates,
  writeReason,
  onQueued,
}: {
  inst: InstanceSummary;
  world: WorldRef;
  list: ResourceResult<WorldDataPacksDto>;
  view: ReturnType<typeof useModuleView>;
  updates: readonly DataPackUpdateDto[] | null;
  writeReason: string | undefined;
  onQueued(fileName: string): void;
}) {
  // 列表读到、增删一行、空状态与列表互换时，下面的说明从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();
  const recorded = list.status === "ready" ? list.data.recorded : true;
  return (
    <div ref={reflow} className={styles.stack}>
      <Appear>
        {!recorded && (
          <Callout key="unrecorded" tone="info">
            {COPY.unrecorded}
          </Callout>
        )}
      </Appear>
      <Loadable view={view.view === "pending" || view.view === "skeleton" ? view.view : "content"} skeleton={<PacksSkeleton />}>
        {() => {
          if (list.status === "error") return <ModuleError title={COPY.loadError} error={list.error} onRetry={list.reload} />;
          if (list.status !== "ready") throw new Error("数据包列表的加载门已放行，列表却还在读取");
          const packs = list.data.packs;
          return (
            <Appear>
              {packs.length === 0 ? (
                <EmptyState key="empty" compact scene="map" title={COPY.emptyTitle} body={COPY.emptyBody} />
              ) : (
                <PackRows key="rows" inst={inst} world={world} packs={packs} recorded={list.data.recorded} updates={updates} writeReason={writeReason} onQueued={onQueued} />
              )}
            </Appear>
          );
        }}
      </Loadable>
      <Appear>{view.slow && <SlowHint key="slow" slow />}</Appear>
    </div>
  );
}

/** 第二行：包里的说明；游戏不会加载的包写明原因。 */
function packMeta(pack: DataPackDto): { text: string | null; warn: boolean } {
  if (pack.meta.kind === "missing") return { text: COPY.metaMissing, warn: true };
  if (pack.meta.kind === "unreadable") return { text: COPY.metaUnreadable(pack.meta.reason), warn: true };
  return { text: pack.meta.description, warn: false };
}

function PackRows({
  inst,
  world,
  packs,
  recorded,
  updates,
  writeReason,
  onQueued,
}: {
  inst: InstanceSummary;
  world: WorldRef;
  packs: readonly DataPackDto[];
  recorded: boolean;
  updates: readonly DataPackUpdateDto[] | null;
  writeReason: string | undefined;
  /** 这个包的更新已排上任务。 */
  onQueued(fileName: string): void;
}) {
  const actions = useLauncherActions();
  const run = useRunner();
  // 启停与移除不走任务：请求回来之前这一行的操作先禁用，免得第二个请求撞上已经移走的文件
  const [pending, setPending] = useState<ReadonlySet<string>>(new Set());
  const hold = (fileName: string, work: () => Promise<void>, title: string) => {
    setPending((s) => new Set(s).add(fileName));
    void run(work, title).then(() =>
      setPending((s) => {
        const next = new Set(s);
        next.delete(fileName);
        return next;
      }),
    );
  };

  const toggle = (pack: DataPackDto) => hold(pack.file_name, () => actions.setDataPackEnabled(inst.id, world.dir, pack.file_name, !pack.enabled), COPY.error.toggle);
  const trash = (pack: DataPackDto) =>
    hold(
      pack.file_name,
      async () => {
        await actions.trashDataPack(inst.id, world.dir, pack.file_name);
        actions.toast("info", COPY.trashed(pack.file_name));
      },
      COPY.error.trash,
    );
  const update = (found: DataPackUpdateDto) => {
    void run(
      () =>
        actions.installResource({
          resourceType: "data_pack",
          platform: found.platform,
          projectId: found.project_id,
          name: found.title === null ? found.file_name : found.title,
          targets: [{ instanceId: inst.id, fileVersionId: found.latest.version_id, world: world.dir, optional: [] }],
        }),
      COPY.error.update,
    ).then((outcome) => {
      // 新版本与旧文件同名时，装好后列表里还是这一行：排上任务就收起它的「可更新」，免得装完还显示有新版本
      if (outcome.ok) onQueued(found.file_name);
    });
  };

  return (
    <List variant="flush">
      {packs.map((pack) => {
        const meta = packMeta(pack);
        // 换下来的旧文件不在列表里了，它的更新也就不再显示
        const found = updates === null ? undefined : updates.find((u) => u.file_name === pack.file_name);
        const busy = pending.has(pack.file_name);
        return (
          <ListRow
            key={pack.file_name}
            inactive={!pack.enabled}
            leading={<Thumb url={pack.icon} kind="datapack" hue={hueOf(pack.file_name)} size={40} inactive={!pack.enabled} />}
            title={
              <span className={styles.rowTitle}>
                <span className={styles.ellipsis}>{pack.file_name}</span>
                {pack.is_dir && (
                  <Tag tone="neutral" size="sm">
                    {COPY.folderPack}
                  </Tag>
                )}
                {found !== undefined && (
                  <Tag tone="info" size="sm">
                    {COPY.updateTo(found.latest.version_number)}
                  </Tag>
                )}
              </span>
            }
            meta={
              meta.text === null ? (
                formatBytes(pack.size_bytes)
              ) : (
                <span className={styles.packMeta} data-tone={meta.warn ? "warn" : undefined} title={meta.text}>
                  {meta.text}
                </span>
              )
            }
            trailing={
              <span className={styles.rowActions}>
                {found !== undefined && (
                  <Button size="sm" aria-label={COPY.updateLabel(pack.file_name)} disabledReason={writeReason} onClick={() => update(found)}>
                    {COPY.update}
                  </Button>
                )}
                {recorded && (
                  <Toggle
                    checked={pack.enabled}
                    onChange={() => toggle(pack)}
                    ariaLabel={COPY.toggleLabel(pack.file_name, pack.enabled)}
                    disabled={busy}
                    disabledReason={writeReason}
                  />
                )}
                <IconButton icon="trash" size="sm" label={COPY.trashLabel(pack.file_name)} disabled={busy} disabledReason={writeReason} onClick={() => trash(pack)} />
              </span>
            }
          />
        );
      })}
    </List>
  );
}
