import { AnimatePresence, motion, useIsPresent } from "framer-motion";
import { useState, type ReactNode, type Ref } from "react";
import { KindTile, WorldModeTile, type WorldMode } from "../../../art/illustrations/FeatureTile";
import { ACTION_ERROR, INSTANCE_IN_USE_COPY, LAUNCH_COPY } from "../../../copy/flows";
import { PACK_CHECK_COPY } from "../../../copy/pack-follow";
import type { InstanceSummary } from "../../../domain/adapt";
import { formatBytes, formatRelativeLabel } from "../../../domain/format";
import type { LaunchView } from "../../../launch/launchView";
import { useMounted } from "../../../lib/useMounted";
import { useInsertItem } from "../../../lib/useInsertItem";
import { useReflow } from "../../../lib/reflow";
import { cx } from "../../../lib/util";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions, useLauncherSelector, useNow } from "../../../state/launcher";
import type { InstanceContentDto, WorldDto } from "../../../state/queries/instance";
import { invalidate, type ResourceResult } from "../../../state/resource";
import { launchAdmission, sameAdmission, sessionOf } from "../../../state/selectors";
import { isLoadingPhase } from "../../../state/session";
import { Button } from "../../../ui/Button";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { EmptyState } from "../../../ui/EmptyState";
import { IconButton } from "../../../ui/IconButton";
import { Loadable } from "../../../ui/Loadable";
import type { MenuEntry } from "../../../ui/Menu";
import { MenuButton } from "../../../ui/MenuButton";
import { MoreMenu } from "../../../ui/MoreMenu";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { OVERVIEW_COPY, WORLD_BACKUP_COPY, WORLD_OPS_COPY } from "../copy";
import { DataPacksModal } from "../DataPacksModal";
import styles from "../instance.module.css";
import { enterWorldBlock, sortWorlds, worldName, worldsPlaceholder, WORLDS_PREVIEW, type EnterWorldBlock } from "../model";
import { brokenBlockReason, type InstanceOps } from "../ops";
import { FolderButton, loadableView, ModuleError, SlowHint, useModuleView } from "../parts";
import { RECOVER_WORLD_COPY } from "../recover-copy";
import { RecoverWorldsModal } from "../RecoverWorldsModal";
import { useWorldOps, WorldBackupsModal, worldRef, type WorldRef } from "../WorldBackupsModal";
import { CopyWorldsModal, ImportWorldsModal, IMPORTABLE_WORLDS_RESOURCE, RenameWorldModal } from "../WorldOpsModals";
import { RowSkeletons } from "./InstanceCards";

/**
 * 「进入」的禁用原因。仍在安装、要先修复，以及带对象的结论（被当作基底、依赖的实例正忙、准入规则）与启动入口说同一句。
 * 要先修复只给修得好的实例：整合包没导入完、补全修不好的经 brokenBlockReason 换成各自的说法。
 */
function enterWorldReason(inst: InstanceSummary, block: EnterWorldBlock): string {
  if (block === "checking") return PACK_CHECK_COPY.busyReason;
  if (block === "installing") return LAUNCH_COPY.stillInstalling;
  if (block === "broken") return brokenBlockReason(inst, LAUNCH_COPY.needsRepair);
  if (typeof block === "string") return OVERVIEW_COPY.enterWorldBlocked[block];
  if (block.kind === "inherited") return INSTANCE_IN_USE_COPY.launch(block.usedBy);
  if (block.kind === "base_busy") return LAUNCH_COPY.baseBusy(block.base, block.activity);
  return LAUNCH_COPY.admission(block);
}

const MODE_TILE: Readonly<Record<keyof typeof OVERVIEW_COPY.mode, WorldMode | null>> = {
  survival: "survival",
  creative: "creative",
  adventure: "adventure",
  hardcore: "hardcore",
  spectator: null,
};

export function WorldsCard({ inst, view, content, ops }: { inst: InstanceSummary; view: LaunchView; content: ResourceResult<InstanceContentDto>; ops: InstanceOps }) {
  const now = useNow(30_000);
  // 不经 useLaunch：它按片订阅的启动视图随下载进度变，页面传进来的 view 只在阶段变化时变，存档行用它就够了
  const actions = useLauncherActions();
  const run = useRunner();
  // 直达按世界文件夹名：level.dat 里的世界名可以重名，也可以和文件夹名不同
  const enter = (dirName: string) => void run(() => actions.quickPlay(inst.id, { kind: "singleplayer", world_dir_name: dirName }), ACTION_ERROR.launch(inst.name));
  const [expanded, setExpanded] = useState(false);
  const worldOps = useWorldOps(inst, ops);
  const { pickFile, pickFolder } = useShell();
  // 页面的启动视图只在就绪时带着准入，失败、已结束的会话视图没有：单独订阅一份，别的局阶段推进时结果不变就不重渲染
  const admission = useLauncherSelector((s) => launchAdmission(s, inst), sameAdmission);
  // 已结束的会话仍可能占着页面视图，整合包预检、自动对齐和直达目标按当前状态订阅。
  const preflight = useLauncherSelector((s) => {
    if (s.packChecks[inst.id] !== undefined) return "checking";
    return s.packSyncLaunches.has(inst.id) ? "installing" : null;
  });
  const launchingWorld = useLauncherSelector((s) => {
    const session = sessionOf(s, inst.id);
    const check = s.packChecks[inst.id];
    const quickPlay = session !== null && isLoadingPhase(session.phase)
      ? session.quickPlay
      : (check === undefined ? s.packSyncLaunches.get(inst.id) : check.quickPlay);
    return quickPlay?.kind === "singleplayer" ? quickPlay.world_dir_name : null;
  });
  const block = enterWorldBlock(inst, preflight ?? view.kind, worldOps.worldTask, admission);
  const enterReason = block === null ? undefined : enterWorldReason(inst, block);
  // 弹窗关上后仍记着最近看的那个存档：退场动画期间标题与列表不变成空的
  const [backupsOf, setBackupsOf] = useState<WorldRef | null>(null);
  const [backupsOpen, setBackupsOpen] = useState(false);
  const [recovering, setRecovering] = useState(false);
  // 导入、复制、重命名的弹窗只在打开时挂载，同时只开一个
  const [dialog, setDialog] = useState<{ kind: "import"; source: string } | { kind: "copy"; world: string } | { kind: "rename"; world: WorldRef } | null>(null);
  const [packsOf, setPacksOf] = useState<WorldRef | null>(null);
  const [packsOpen, setPacksOpen] = useState(false);
  const load = useModuleView(content);
  const worlds = content.status === "ready" ? sortWorlds(content.data.worlds) : [];
  const total = worlds.reduce((sum, w) => sum + w.size_bytes, 0);
  const shown = expanded ? worlds : worlds.slice(0, WORLDS_PREVIEW);
  // 读到之前先占住副标题那一行（null），卡头不因文案晚到变高；实例列表已说没有存档时读到后也没有这一行，不占。
  // 读不出来与一个存档都没有时正文已经写明，卡头不留这一行
  const loading = load.view === "pending" || load.view === "skeleton";
  const subtitle =
    (loading && inst.worldCount === 0) || (!loading && worlds.length === 0)
      ? undefined
      : loading
        ? null
        : OVERVIEW_COPY.worldsSubtitle(worlds.length, total);

  const pickSource = (pick: () => Promise<string | null>) => {
    void run(async () => {
      const source = await pick();
      if (source === null) return;
      // 同一个文件改过之后再选要重新读，不用上次的结果
      invalidate(IMPORTABLE_WORLDS_RESOURCE);
      setDialog({ kind: "import", source });
    }, ACTION_ERROR.findWorlds);
  };
  const importItems: MenuEntry[] = [
    { label: WORLD_OPS_COPY.importArchive, icon: "archive", disabled: worldOps.manageReason !== undefined, disabledReason: worldOps.manageReason, onSelect: () => pickSource(() => pickFile("world")) },
    { label: WORLD_OPS_COPY.importFolder, icon: "folder-open", disabled: worldOps.manageReason !== undefined, disabledReason: worldOps.manageReason, onSelect: () => pickSource(() => pickFolder("world")) },
  ];

  return (
    <Card>
      <CardHeader
        icon="world"
        title={OVERVIEW_COPY.worldsTitle}
        subtitle={subtitle}
        actions={
          <>
            <MenuButton items={importItems} placement="bottom-end" trigger={(props) => <IconButton {...props} icon="upload" size="sm" label={WORLD_OPS_COPY.importMenu} />} />
            <IconButton icon="history" label={RECOVER_WORLD_COPY.open} size="sm" disabledReason={worldOps.recoverReason} onClick={() => setRecovering(true)} />
            <FolderButton ops={ops} target="saves" label={OVERVIEW_COPY.openSaves} size="sm" />
          </>
        }
      />
      {/* 读到之前按实例列表里的存档数画同样多的占位行，读到后卡片高度不变，第二行的卡片不被推下去 */}
      <Loadable view={loadableView(load.view)} skeleton={<WorldsSkeleton count={inst.worldCount} />}>
        {() => {
          if (content.status === "loading") throw new Error("加载门已放行，存档查询却还在加载");
          if (content.status === "error") return <ModuleError title={OVERVIEW_COPY.worldsError} error={content.error} onRetry={content.reload} />;
          if (worlds.length === 0) return <EmptyState compact scene="map" title={OVERVIEW_COPY.worldsEmptyTitle} body={OVERVIEW_COPY.worldsEmptyBody} />;
          return (
            <>
              <WorldRows worlds={shown}>
                {(w, i) => {
                  const name = worldName(w);
                  const tile = w.mode === null ? null : MODE_TILE[w.mode];
                  return (
                    <>
                      {tile === null ? <KindTile kind="unknown" /> : <WorldModeTile mode={tile} />}
                      <div className={styles.rowMain}>
                        <span className={styles.rowTitle}>
                          <span className={styles.ellipsis}>{name}</span>
                          {i === 0 && w.last_played !== null && (
                            <Tag tone="accent" size="sm">
                              {OVERVIEW_COPY.recent}
                            </Tag>
                          )}
                        </span>
                        <span className={styles.rowSub}>
                          {w.level_status === "unreadable" ? (
                            OVERVIEW_COPY.worldUnreadable
                          ) : (
                            <>
                              <span data-mode={w.mode === null ? undefined : w.mode} className={styles.modeText}>
                                {w.mode === null ? OVERVIEW_COPY.modeUnknown : OVERVIEW_COPY.mode[w.mode]}
                              </span>
                              {` · ${w.last_played === null ? OVERVIEW_COPY.worldNeverPlayed : formatRelativeLabel(w.last_played, now)}`}
                            </>
                          )}
                        </span>
                      </div>
                      <span className={cx(styles.rowMeta, styles.worldSize)}>{formatBytes(w.size_bytes)}</span>
                      <IconButton
                        icon="play"
                        label={OVERVIEW_COPY.enterWorld(name)}
                        size="sm"
                        loading={launchingWorld === w.dir_name}
                        disabledReason={enterReason}
                        onClick={() => enter(w.dir_name)}
                      />
                      <IconButton icon="folder" label={OVERVIEW_COPY.openWorld(name)} size="sm" onClick={() => ops.openFolder("world", w.dir_name)} />
                      <MoreMenu
                        size="sm"
                        label={WORLD_BACKUP_COPY.rowMenu(name)}
                        items={worldOps.menu(worldRef(w), {
                          viewBackups: () => {
                            setBackupsOf(worldRef(w));
                            setBackupsOpen(true);
                          },
                          copy: () => setDialog({ kind: "copy", world: w.dir_name }),
                          rename: () => setDialog({ kind: "rename", world: worldRef(w) }),
                          dataPacks: () => {
                            setPacksOf(worldRef(w));
                            setPacksOpen(true);
                          },
                        })}
                      />
                    </>
                  );
                }}
              </WorldRows>
              {worlds.length > WORLDS_PREVIEW && (
                <div className={styles.cardFoot}>
                  <Button variant="ghost" size="sm" onClick={() => setExpanded((v) => !v)}>
                    {expanded ? OVERVIEW_COPY.collapse : OVERVIEW_COPY.expandWorlds(worlds.length - WORLDS_PREVIEW)}
                  </Button>
                </div>
              )}
            </>
          );
        }}
      </Loadable>
      <SlowHint slow={load.slow} />
      {backupsOf !== null && <WorldBackupsModal inst={inst} world={backupsOf} open={backupsOpen} onClose={() => setBackupsOpen(false)} worldOps={worldOps} />}
      <AnimatePresence>{recovering && <RecoverWorldsModal key="recover" inst={inst} worldOps={worldOps} onClose={() => setRecovering(false)} />}</AnimatePresence>
      <AnimatePresence>
        {dialog !== null && dialog.kind === "import" && (
          <ImportWorldsModal
            key="import"
            inst={inst}
            source={dialog.source}
            existing={worlds.map((w) => w.dir_name)}
            lockReason={worldOps.manageReason}
            onClose={() => setDialog(null)}
          />
        )}
        {dialog !== null && dialog.kind === "copy" && (
          <CopyWorldsModal key="copy" inst={inst} worlds={worlds} initial={dialog.world} lockReason={worldOps.manageReason} onClose={() => setDialog(null)} />
        )}
        {dialog !== null && dialog.kind === "rename" && <RenameWorldModal key="rename" inst={inst} world={dialog.world} lockReason={worldOps.replaceReason} onClose={() => setDialog(null)} />}
      </AnimatePresence>
      {/* 按存档重挂：上一个存档的检查结果不带到这一个 */}
      {packsOf !== null && <DataPacksModal key={packsOf.dir} inst={inst} world={packsOf} open={packsOpen} onClose={() => setPacksOpen(false)} ops={ops} worldOps={worldOps} />}
    </Card>
  );
}

/**
 * 存档行的列表：游戏退出后重读、最近玩过的排到第一，或新建了存档、展开收起时，行不在原地瞬移。
 * 新来的行淡入并从略小处落到位，走掉的行抽出布局原地淡出，其余行从旧位置滑到新位置（列表挂着让位）。
 * 列表挂载时就在的行不单独入场：它们跟着模块内容一起淡入。
 */
function WorldRows({ worlds, children }: { worlds: readonly WorldDto[]; children(world: WorldDto, index: number): ReactNode }) {
  const reflow = useReflow<HTMLUListElement>();
  const mounted = useMounted();
  return (
    <ul ref={reflow} className={styles.rows}>
      <AnimatePresence mode="popLayout">
        {worlds.map((w, i) => (
          <WorldRow key={w.dir_name} entering={mounted.current}>
            {children(w, i)}
          </WorldRow>
        ))}
      </AnimatePresence>
    </ul>
  );
}

/**
 * popLayout 量尺寸、把退场的行抽出布局要用 ref，由 AnimatePresence 递进来，落到 li 上。
 * 退场时已经不是列表的一行，不接受指针与焦点。减少动画时只留透明度（缩放在那里是一步到位的）。
 */
function WorldRow({ ref, entering, children }: { ref?: Ref<HTMLLIElement>; entering: boolean; children: ReactNode }) {
  const present = useIsPresent();
  const item = useInsertItem();
  return (
    <motion.li ref={ref} className={styles.row} inert={!present} initial={entering ? item.initial : false} animate={item.animate} exit={item.exit}>
      {children}
    </motion.li>
  );
}

/** 存档卡读到之前的占位：形状按实例列表里的存档数定（见 worldsPlaceholder），没有文字，退场叠在内容上淡出时也不留字。 */
function WorldsSkeleton({ count }: { count: number | null }) {
  const shape = worldsPlaceholder(count);
  if (shape.kind === "empty") return <EmptySkeleton />;
  return (
    <>
      <RowSkeletons rows={shape.rows} />
      {shape.foot && (
        <div className={styles.cardFoot}>
          <Skeleton shape="block" width={112} height={30} radius="sm" />
        </div>
      )}
    </>
  );
}

/** 紧凑空状态的轮廓：插画 64、标题一行、正文一行，与 EmptyState compact 的几何一致。 */
function EmptySkeleton() {
  return (
    <div className={styles.emptySkeleton}>
      <Skeleton shape="square" size={64} />
      <span className={styles.emptySkeletonTitle}>
        <Skeleton shape="text" width={96} />
      </span>
      <span className={styles.emptySkeletonBody}>
        <Skeleton shape="text" width={220} />
      </span>
    </div>
  );
}
