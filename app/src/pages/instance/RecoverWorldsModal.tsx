// 「从备份恢复」弹窗：先列本实例里已删除、但还有备份的存档，再列别的实例（含已删除的实例）与共用存档留下的备份，
// 选一份恢复成本实例的新存档，从不替换现有的存档。存档行给出最近一份备份，较早的几份展开后才列。
// 列表每次打开都重读：存档随时会在游戏里被删，别的实例也随时会被删除。

import { useRef, useState } from "react";
import { ACTION_ERROR, CONFIRM_COPY } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes, formatRelativeLabel } from "../../domain/format";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useNow } from "../../state/launcher";
import { invalidate, useResource, type ResourceResult } from "../../state/resource";
import { recoverableWorldsKey, type RecoverableWorldDto, type RecoverableWorldsDto, type WorldBackupDto } from "../../state/store";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { SectionTitle } from "../../ui/SectionTitle";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { WORLD_BACKUP_COPY } from "./copy";
import styles from "./instance.module.css";
import { loadableView, ModuleError, SlowHint, useModuleView } from "./parts";
import { RECOVER_WORLD_COPY } from "./recover-copy";
import recoverStyles from "./recover.module.css";
import { backupMoment, type WorldOps } from "./WorldBackupsModal";

const COPY = RECOVER_WORLD_COPY;

function useRecoverableWorlds(instanceId: string): ResourceResult<RecoverableWorldsDto> {
  const actions = useLauncherActions();
  const key = recoverableWorldsKey(instanceId);
  // 挂上后第一次见到这个 key 先丢掉缓存里的旧结果：弹窗每次打开都要反映此刻盘上的样子
  const fresh = useRef<string | null>(null);
  if (fresh.current !== key) {
    fresh.current = key;
    invalidate(key);
  }
  return useResource(key, () => actions.listRecoverableWorlds(instanceId));
}

/** 一个来源下的一个存档：同名存档可以出现在好几个实例里。 */
function worldKey(world: RecoverableWorldDto): string {
  return world.source.scope === "shared" ? `shared|${world.world}` : `instance|${world.source.id}|${world.world}`;
}

/** 界面上的存档名：最近一份备份时 level.dat 里的名字，读不出时用文件夹名。 */
function displayName(world: RecoverableWorldDto): string {
  const newest = world.backups[0];
  return newest.level_name === null ? world.world : newest.level_name;
}

function sourceLabel(world: RecoverableWorldDto): string {
  if (world.source.scope === "shared") return COPY.sourceShared;
  return world.instance_deleted ? COPY.sourceDeleted(world.source.id) : COPY.sourceInstance(world.source.id);
}

export interface RecoverWorldsModalProps {
  inst: InstanceSummary;
  worldOps: WorldOps;
  onClose(): void;
}

export function RecoverWorldsModal({ inst, worldOps, onClose }: RecoverWorldsModalProps) {
  const list = useRecoverableWorlds(inst.id);
  // 加载门与展开状态放在渲染 Modal 的这一层：骨架换成列表、展开收起时这一层重渲染，面板才接得住尺寸变化
  const view = useModuleView(list);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  const toggle = (key: string) =>
    setExpanded((s) => {
      const next = new Set(s);
      if (!next.delete(key)) next.add(key);
      return next;
    });
  return (
    <Modal open onClose={onClose} size="md" icon="history" title={COPY.open} subtitle={COPY.subtitle(inst.name)}>
      <RecoverBody inst={inst} list={list} view={view} expanded={expanded} onToggle={toggle} restoreReason={worldOps.restoreReason} onClose={onClose} />
    </Modal>
  );
}

/**
 * 别处存档行的第二行：来源在前、放不下时截成省略号，悬停看全名；最近一份备份的时刻在后、不截。
 * 整行一起省略时，英文的来源与时刻都长，末尾的相对时间先被截掉。
 */
function ElsewhereMeta({ source, moment }: { source: string; moment: string }) {
  return (
    <span className={recoverStyles.meta}>
      <span className={recoverStyles.source} title={source}>
        {source}
      </span>
      <span className={recoverStyles.moment}>{moment}</span>
    </span>
  );
}

/** 读取中的占位：典型的 2 行存档，行高、分隔线与贴边列表的中号行一致。 */
function RecoverSkeleton() {
  return (
    <div className={styles.backupSkeleton}>
      {[0, 1].map((i) => (
        <div key={i} className={styles.backupSkeletonRow}>
          <span className={styles.backupSkeletonTitle}>
            <Skeleton shape="text" width="48%" />
          </span>
          <span className={styles.rowActions}>
            <Skeleton shape="block" width={50} height={30} radius="sm" />
          </span>
        </div>
      ))}
    </div>
  );
}

function RecoverBody({
  inst,
  list,
  view,
  expanded,
  onToggle,
  restoreReason,
  onClose,
}: {
  inst: InstanceSummary;
  list: ResourceResult<RecoverableWorldsDto>;
  view: ReturnType<typeof useModuleView>;
  expanded: ReadonlySet<string>;
  onToggle(key: string): void;
  restoreReason: string | undefined;
  onClose(): void;
}) {
  const now = useNow(30_000);
  const actions = useLauncherActions();
  const run = useRunner();
  const { confirm } = useShell();
  // 列表读到、展开收起、空状态与列表互换时，后面的分组与注记从原位置滑过去
  const reflow = useReflow<HTMLDivElement>();

  const restore = async (world: RecoverableWorldDto, backup: WorldBackupDto) => {
    const name = displayName(world);
    const ok = await confirm({ ...COPY.confirm(name, backupMoment(backup.created_at), inst.name), cancelLabel: CONFIRM_COPY.cancel, tone: "primary" });
    if (!ok) return;
    const outcome = await run(() => actions.recoverWorld(inst.id, world.source, world.world, name, backup.file), ACTION_ERROR.restoreWorld);
    // 入队即关上：恢复期间实例在备份恢复中，这里的其余存档都恢复不了，进度在下载任务里
    if (outcome.ok) onClose();
  };

  const rows = (worlds: readonly RecoverableWorldDto[]) =>
    worlds.flatMap((w) => {
      const key = worldKey(w);
      const name = displayName(w);
      const [newest, ...older] = w.backups;
      const open = expanded.has(key);
      const moment = (b: WorldBackupDto) => WORLD_BACKUP_COPY.moment(backupMoment(b.created_at), formatRelativeLabel(b.created_at, now));
      const restoreButton = (b: WorldBackupDto) => (
        <Button size="sm" aria-label={COPY.restoreLabel(name, backupMoment(b.created_at))} disabledReason={restoreReason} onClick={() => void restore(w, b)}>
          {COPY.restore}
        </Button>
      );
      return [
        <ListRow
          key={key}
          title={
            <span className={styles.rowTitle}>
              <span className={styles.ellipsis}>{name}</span>
            </span>
          }
          meta={w.missing ? moment(newest) : <ElsewhereMeta source={sourceLabel(w)} moment={moment(newest)} />}
          trailing={
            <span className={styles.rowActions}>
              <span className={styles.rowMeta}>{formatBytes(newest.size_bytes)}</span>
              {restoreButton(newest)}
              {older.length > 0 ? (
                <IconButton
                  icon={open ? "chevron-up" : "chevron-down"}
                  label={open ? COPY.hideOlder : COPY.showOlder(older.length)}
                  size="sm"
                  aria-expanded={open}
                  onClick={() => onToggle(key)}
                />
              ) : (
                <span className={recoverStyles.toggleSlot} />
              )}
            </span>
          }
        />,
        ...(open
          ? older.map((b) => (
              <ListRow
                key={`${key}|${b.file}`}
                size="sm"
                title={
                  <span className={styles.rowTitle} data-muted="">
                    <Tag tone={b.kind === "manual" ? "accent" : "neutral"} size="sm">
                      {WORLD_BACKUP_COPY.kindLabel[b.kind]}
                    </Tag>
                    <span className={styles.ellipsis}>{moment(b)}</span>
                  </span>
                }
                trailing={
                  <span className={styles.rowActions}>
                    <span className={styles.rowMeta}>{formatBytes(b.size_bytes)}</span>
                    {restoreButton(b)}
                    <span className={recoverStyles.toggleSlot} />
                  </span>
                }
              />
            ))
          : []),
      ];
    });

  return (
    <div ref={reflow} className={styles.stack}>
      <Loadable view={loadableView(view.view)} skeleton={<RecoverSkeleton />}>
        {() => {
          if (list.status === "error") return <ModuleError title={COPY.loadError} error={list.error} onRetry={list.reload} />;
          if (list.status !== "ready") throw new Error("可恢复存档的加载门已放行，列表却还在读取");
          const missing = list.data.worlds.filter((w) => w.missing);
          const elsewhere = list.data.worlds.filter((w) => !w.missing);
          const unreadable = list.data.unreadable.length;
          return (
            <div className={styles.stack}>
              <Appear>
                {/* 有备份清单无法解析时不能说「暂无」，只留下面那条提示 */}
                {list.data.worlds.length === 0 && unreadable === 0 && <EmptyState key="empty" compact scene="clock" title={COPY.emptyTitle} body={COPY.emptyBody} />}
                {missing.length > 0 && (
                  <section key="missing" className={styles.stack}>
                    <SectionTitle level={3}>{COPY.missingTitle}</SectionTitle>
                    <List variant="flush">{rows(missing)}</List>
                  </section>
                )}
                {elsewhere.length > 0 && (
                  <section key="elsewhere" className={styles.stack}>
                    <SectionTitle level={3}>{COPY.elsewhereTitle}</SectionTitle>
                    <List variant="flush">{rows(elsewhere)}</List>
                  </section>
                )}
                {unreadable > 0 && (
                  <Callout key="unreadable" tone="warn">
                    {COPY.unreadable(unreadable)}
                  </Callout>
                )}
              </Appear>
            </div>
          );
        }}
      </Loadable>
      <Appear>{view.slow && <SlowHint key="slow" slow />}</Appear>
    </div>
  );
}
