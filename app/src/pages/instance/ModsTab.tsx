// Mod 管理：吸顶工具条（搜索、状态筛选、打开文件夹、全部更新、添加）+ 表格。总数与启用、停用的个数由筛选分段的计数给出，
// 工具条与表格之间只在有另外要说的时候出现一行：整合包只列出一部分 Mod 的说明、更新任务的进度。
// 选中至少一行时工具条原位换成批量操作条；全部更新与批量更新都先打开更新预览，勾选后才入队。
// 游戏运行中（含加载中）与安装中禁用全部 Mod 文件操作：JVM 占着文件，Windows 下改名、替换、删除都会失败。
// 忽略更新只改记录、不碰 jar，游戏运行不挡；但写卷宗要占住实例，安装、补全、改名、删除进行中禁用。
// 把 .jar 拖进这一页就是添加本地 Mod：锁定规则与上面的文件操作同一条，只在这一页收。
// 可更新项在实例页打开时查一次；检查结果带着它查过哪些文件，切到这一页重读出的列表里有没查过的（玩家在资源管理器里放进来的）就再查一次。
// Modrinth 整合包实例按整合包记录给 Mod 标「来自整合包」：删除的下次更新整合包时会被补回，移除确认与更新预览都说明这一点。

import { AnimatePresence } from "framer-motion";
import { useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { ACTION_ERROR, EXTRA_LOADER_NAME, sentence, unreadableHint } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { externalLoader, recognizedLoader, repairRefusal } from "../../domain/rules";
import { SPRING_PARAMS } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { cssVars } from "../../lib/util";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector, useNow } from "../../state/launcher";
import type { ModUpdatesDto, UpdateHold } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import { isStartedTask, progressTrack } from "../../state/tasks";
import { Appear } from "../../ui/Appear";
import { Banner, BannerSlot } from "../../ui/Banner";
import { Button } from "../../ui/Button";
import { Card, type TierName } from "../../ui/Card";
import { EmptyState } from "../../ui/EmptyState";
import { Loadable } from "../../ui/Loadable";
import { ProgressBar } from "../../ui/ProgressBar";
import { Skeleton } from "../../ui/Skeleton";
import { columnTemplate, HEADER_HEIGHT, ROW_HEIGHT, visibleColumns, type TableColumn } from "../../ui/Table";
import { AddLoaderModal, addLoaderReason } from "./AddLoaderModal";
import { ADD_LOADER_COPY } from "./add-loader-copy";
import { BrokenActions } from "./BrokenActions";
import { MODS_COPY, OVERVIEW_COPY } from "./copy";
import styles from "./instance.module.css";
import { disabledFileName, enabledFileName, isPendingModUpdate, type ModRow } from "./model";
import type { InstanceOps } from "./ops";
import { loadableView, ModuleError, SlowHint } from "./parts";
import { isInactiveRow, modColumns, modRowKey, ModTable, useRowReflow, type RowActions } from "./mods-tab/ModColumns";
import { useModPanels } from "./mods-tab/ModPanels";
import { ModsToolbar } from "./mods-tab/ModsToolbar";
import { useJarDrop, useModList } from "./mods-tab/useModList";

export interface ModsTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  updates: ResourceResult<ModUpdatesDto>;
}

const SKELETON_ROWS = 6;

/** 「新增」标签按小时刷新就够：边界在第 7 天，差一小时没人在意。 */
const NEW_TAG_TICK_MS = 60 * 60 * 1000;
/**
 * 更新检查、Mod 列表重读结束后，紧凑档第二行的让位再挂多久（毫秒）。结果到达的那次提交改了第二行，观察者要到下一帧才报上来，
 * 同一次提交里摘掉会连同没报的变化一起丢掉。留一个 settle 弹簧的时长，余量足够；已经起步的滑动不随摘除中断。
 */
const ROW_REFLOW_HOLD_MS = SPRING_PARAMS.settle.duration * 1000;

/** active 为真时为真，转假之后再保持 holdMs 毫秒；保持期间又转真，下一次转假从头算。 */
function useHeld(active: boolean, holdMs: number): boolean {
  const [held, setHeld] = useState(false);
  const [was, setWas] = useState(active);
  if (was !== active) {
    setWas(active);
    setHeld(!active);
  }
  useEffect(() => {
    if (!held) return;
    const timer = setTimeout(() => setHeld(false), holdMs);
    return () => clearTimeout(timer);
  }, [held, holdMs]);
  return active || held;
}

export function ModsTab({ inst, queryId, ops, updates }: ModsTabProps) {
  useJarDrop(inst, ops.modsReason);
  if (recognizedLoader(inst) === null) return <UnrecognizedMods inst={inst} ops={ops} />;
  if (inst.loader === "vanilla") return <VanillaMods inst={inst} lockReason={ops.addLoaderLockReason} />;
  return <ModdedMods inst={inst} queryId={queryId} ops={ops} updates={updates} />;
}

/**
 * 版本信息读不出来的实例：说不出它是不是原版，也就不给安装加载器的入口，说明原因、给与概览损坏横幅相同的几个按钮。
 * 补全进行中同样走这里：按钮带原因禁用，补全完、版本信息读得出来后换成 Mod 列表或原版的说明。
 */
function UnrecognizedMods({ inst, ops }: { inst: InstanceSummary; ops: InstanceOps }) {
  return (
    <Card padding="lg">
      <EmptyState
        scene="book"
        titleAs="h2"
        title={MODS_COPY.unrecognizedTitle}
        body={MODS_COPY.unrecognizedBody(unrecognizedReason(inst, ops.modsReason))}
        action={<BrokenActions inst={inst} ops={ops} />}
      />
    </Card>
  );
}

/** 版本信息为什么读不出来，已补好句末标点。损坏的与概览横幅的正文同一套说法；安装中的不带损坏原因，写挡着 Mod 改动的是什么。 */
function unrecognizedReason(inst: InstanceSummary, modsReason: string | undefined): string {
  const refusal = repairRefusal(inst);
  if (refusal !== null) return inst.unrepairableKind === "unreadable" ? OVERVIEW_COPY.unreadableBody(sentence(refusal), unreadableHint(inst.incomplete !== null)) : sentence(refusal);
  const reason = inst.brokenReason !== null ? inst.brokenReason : modsReason;
  if (reason === undefined) throw new Error(`实例 ${inst.id} 的版本信息读不出来，却没有原因`);
  return sentence(reason);
}

/**
 * 原版实例：先给它装上加载器（装好后这一页就换成 Mod 列表），或者另建一个带加载器的实例。只装着 OptiFine 或 LiteLoader 的实例同样走这里，
 * 但装不了别的加载器：说明换成已安装什么、请新建实例，安装加载器的按钮由 addLoaderReason 禁用。
 */
function VanillaMods({ inst, lockReason }: { inst: InstanceSummary; lockReason: string | undefined }) {
  const { openCreateInstance } = useShell();
  const [adding, setAdding] = useState(false);
  const reason = addLoaderReason(inst, lockReason);
  const external = externalLoader(inst);
  return (
    <Card padding="lg">
      <EmptyState
        scene="book"
        titleAs="h2"
        title={external === null ? MODS_COPY.vanillaTitle : MODS_COPY.externalTitle}
        body={external === null ? MODS_COPY.vanillaBody(inst.name) : MODS_COPY.externalBody(inst.name, EXTRA_LOADER_NAME[external])}
        action={
          <>
            <Button icon="layers" disabledReason={reason} onClick={() => setAdding(true)}>
              {ADD_LOADER_COPY.action}
            </Button>
            <Button variant="ghost" icon="plus" onClick={() => openCreateInstance({ mcVersion: inst.mcVersion ?? undefined, loaders: "any" })}>
              {MODS_COPY.vanillaAction}
            </Button>
          </>
        }
      />
      <AnimatePresence>{adding && <AddLoaderModal key="add-loader" inst={inst} lockReason={reason} onClose={() => setAdding(false)} />}</AnimatePresence>
    </Card>
  );
}

function ModdedMods({ inst, queryId, ops, updates }: ModsTabProps) {
  const actions = useLauncherActions();
  const { tier } = useShell();
  const { go } = useNav();
  const run = useRunner();
  const now = useNow(NEW_TAG_TICK_MS);
  const list = useModList(inst, queryId, updates);
  const {
    mods, modsData, load, rows, shown, total, partial, query, clearFilters,
    sort, onSortChange, selection, setPending, isUpdating, checkLoading, packArriving,
    toggling, setToggling, togglingNow, isToggling, setOverrides, diskName, setRenamed,
    holdsInFlight, setHoldsInFlight,
  } = list;
  const { onChange: setSelected } = selection;
  const { report, depsPanel, dialogs, remove, openPreview, openRelations, openSwitch } = useModPanels({ inst, queryId, ops, list });
  // 说明行、更新进度、锁定横幅与表格卡互相让位：它们随列表读到、更新起止、游戏启动退出插拔时，下面的块滑过去而不是跳过去。
  // 面板里的栈不在页面一级位置上，页面自带的让位管不到这里
  const stackRef = useReflow<HTMLDivElement>();
  const id = inst.id;
  const lock = ops.modsReason;
  const holdLock = ops.updateHoldReason;

  const toggle = (r: ModRow) => {
    // 上一次启停还没回来时不知道盘上是哪个名字，开关已带原因禁用，这里是第二道防线
    if (toggling.has(r.fileName) || togglingNow.current.has(r.fileName)) return;
    togglingNow.current.add(r.fileName);
    const next = !r.enabled;
    const fileName = diskName(r);
    const base = modsData;
    setOverrides((m) => new Map(m).set(r.fileName, next));
    setToggling((s) => new Set(s).add(r.fileName));
    void run(() => actions.toggleMod(id, fileName, next), ACTION_ERROR.toggleMod).then((outcome) => {
      togglingNow.current.delete(r.fileName);
      setToggling((s) => {
        const rest = new Set(s);
        rest.delete(r.fileName);
        return rest;
      });
      if (!outcome.ok) {
        setOverrides((m) => {
          const copy = new Map(m);
          copy.delete(r.fileName);
          return copy;
        });
        return;
      }
      const landed = next ? enabledFileName(fileName) : disabledFileName(fileName);
      setRenamed((prev) => ({ base, names: new Map(prev.base === base ? prev.names : []).set(r.fileName, landed) }));
      if (next) actions.toast("info", MODS_COPY.enabledToast(r.name));
      else actions.toast("info", MODS_COPY.disabledToast(r.name), MODS_COPY.disabledToastBody(landed));
    });
  };

  const update = (r: ModRow) => {
    setPending((p) => new Set(p).add(r.fileName));
    void run(() => actions.updateMod(id, enabledFileName(r.fileName)), ACTION_ERROR.updateMods).then(() =>
      setPending((p) => {
        const next = new Set(p);
        next.delete(r.fileName);
        return next;
      }),
    );
  };

  const setHold = (r: ModRow, hold: UpdateHold | null) => {
    setHoldsInFlight((n) => n + 1);
    void run(() => actions.setModUpdateHold(id, r.fileName, r.name, hold), ACTION_ERROR.updateHold).then(() => setHoldsInFlight((n) => n - 1));
  };

  /** 「查看详情」：到发现页打开这个工程的详情，适配实例选好当前实例。菜单项只对有来源的行可用。 */
  const openDetails = (r: ModRow) => {
    if (r.platform === null || r.projectId === null) throw new Error(`${r.fileName} 没有平台来源，打不开详情`);
    go({ page: "discover", kind: "mod", forInstance: id, open: { platform: r.platform, projectId: r.projectId } });
  };

  // 行内操作经一份引用不变的转发调到这一次渲染的实现：列定义与行的单元格不因换了一份回调而重画。
  // 事件都发生在提交之后，转发时 latest 已是最新的那一份
  const latest = useRef({ toggle, update, remove, setHold, openRelations, openDetails, openSwitch });
  useLayoutEffect(() => {
    latest.current = { toggle, update, remove, setHold, openRelations, openDetails, openSwitch };
  });
  const [rowActions] = useState<RowActions>(() => ({
    toggle: (r) => latest.current.toggle(r),
    update: (r) => latest.current.update(r),
    remove: (r) => latest.current.remove(r),
    setHold: (r, hold) => latest.current.setHold(r, hold),
    relations: (r) => latest.current.openRelations(r),
    details: (r) => latest.current.openDetails(r),
    switchVersion: (r) => latest.current.openSwitch(r),
    select: (fileName) =>
      setSelected((prev) => {
        const next = new Set(prev);
        if (!next.delete(fileName)) next.add(fileName);
        return next;
      }),
  }));

  // 紧凑档第二行的让位只在它会变的这一段挂：更新检查进行中与结果刚到时（插拔状态标签、挤掉标注），忽略、恢复更新
  // 还没回来时（回来后重读出来的状态标签换文案、变宽变窄；它在写卷宗那一刻就成立，重读的结果再快也赶在挂好之后），
  // 以及 Mod 列表重读期间与刚回来时：「不检查更新」「已锁定版本」与「前置 · 由 X 带入」来自列表而不是更新检查，
  // 忽略回来、拖入 jar 之后列表可能比更新检查晚回来不止一个停留时长（离线时更新检查很快就以失败结束）。
  // 代价是切到这一页与回到前台的那次重读也会挂一下，只在重读期间加一个停留时长。
  // 平时不挂：每个让位各带一对观察者，挂上时还要找滚动祖先，超过 100 行的表格虚拟化后滚动中行反复挂卸，这笔开销会落在每一次滚动上
  const modsRefreshing = mods.status === "ready" && mods.refreshing;
  const rowReflow = useHeld(checkLoading || holdsInFlight > 0 || modsRefreshing, ROW_REFLOW_HOLD_MS);
  const packReflow = useHeld(packArriving, ROW_REFLOW_HOLD_MS);
  // 表格卡的加载门：错误与列表都算到了，卡里按查询结果画
  const tableView = loadableView(load.view);
  const compact = tier === "compact";
  // 让位的开关不进列定义：一次重读它要翻两回，进了列定义每回都换一份列、整表重画
  const bindSub = useRowReflow((compact && rowReflow) || packReflow);
  const columns = useMemo(
    () => modColumns({ compact, lock, holdLock, now, isUpdating, isToggling, actions: rowActions, bindSub }),
    [compact, lock, holdLock, now, isUpdating, isToggling, rowActions, bindSub],
  );
  const noMatch = useMemo(
    () => (
      <EmptyState
        compact
        icon="search"
        title={MODS_COPY.noMatchTitle}
        body={query.trim() !== "" ? MODS_COPY.noMatchQuery(query.trim(), partial) : MODS_COPY.noMatchFilter}
        action={
          <Button variant="ghost" size="sm" onClick={clearFilters}>
            {MODS_COPY.clearFilters}
          </Button>
        }
      />
    ),
    [query, partial, clearFilters],
  );

  return (
    <div ref={stackRef} className={styles.stack}>
      <ModsToolbar id={id} queryId={queryId} ops={ops} list={list} report={report} openPreview={openPreview} />

      <Appear>
        {mods.status === "ready" && partial && inst.modpack !== null && (
          <p key="partial" className={styles.modNote}>
            {MODS_COPY.partialNote(inst.modpack.name, total, rows.length)}
          </p>
        )}
      </Appear>
      <UpdateProgress instanceId={id} />

      {/* 三种锁是同一条横幅换文案（同一个 key 原位更新）；出现时淡入，消失时淡出并让出位置，下面的表格卡由栈的让位滑过去 */}
      <BannerSlot>
        {ops.locks.mods !== null && (
          <Banner
            key="lock"
            tone="info"
            title={
              ops.locks.mods === "running"
                ? MODS_COPY.bannerRunning
                : ops.locks.mods === "moving"
                  ? MODS_COPY.bannerMoving
                  : ops.locks.mods === "cloning"
                    ? MODS_COPY.bannerCloning
                    : MODS_COPY.bannerInstalling
            }
          />
        )}
      </BannerSlot>

      {/* 依赖检查卡：有问题或孤儿前置时淡入，清掉后淡出并让出位置，表格卡由栈的让位滑过去。没有可说的时候不占位 */}
      {depsPanel}

      {/* 卡框常驻：读取中（含骨架还没出现的头 300 ms）占着照真表画的骨架，到了换成表格、空状态或错误，骨架叠在上面淡出。
          表格、空状态、错误三者之后再互换（移除最后一个 Mod、重读失败、重试成功）也交叉淡化：新的一面淡入，旧的一面脱离布局叠在原处淡出。
          卡片裁切溢出：换成更矮的一面时卡片立即变矮，叠在上面淡出的旧面（以及更高的骨架）不越过卡片的下沿 */}
      <Card padding="none" clip className={styles.modCard}>
        <Loadable view={tableView} skeleton={<ModTableSkeleton columns={columns} tier={tier} />}>
          {() => (
            <Appear>
              {mods.status === "error" ? (
                <div key="error" className={styles.modCardBody}>
                  <ModuleError
                    title={MODS_COPY.errorTitle}
                    error={mods.error}
                    onRetry={mods.reload}
                    extra={
                      <Button variant="ghost" size="sm" disabledReason={ops.folderReason("mods")} onClick={() => ops.openFolder("mods")}>
                        {MODS_COPY.openFolder}
                      </Button>
                    }
                  />
                </div>
              ) : rows.length === 0 ? (
                <div key="empty" className={styles.modCardBody}>
                  <EmptyState
                    scene="enchanted-book"
                    titleAs="h2"
                    title={MODS_COPY.emptyTitle}
                    body={MODS_COPY.emptyBody}
                    action={
                      <Button icon="compass" onClick={() => go({ page: "discover", kind: "mod", forInstance: id })}>
                        {MODS_COPY.emptyAction}
                      </Button>
                    }
                  />
                </div>
              ) : (
                <ModTable
                  key="table"
                  label={MODS_COPY.tableLabel}
                  columns={columns}
                  rows={shown}
                  rowKey={modRowKey}
                  density={compact ? "compact" : "regular"}
                  selection={selection}
                  sort={sort}
                  onSortChange={onSortChange}
                  isInactive={isInactiveRow}
                  className={styles.modTable}
                  empty={noMatch}
                />
              )}
            </Appear>
          )}
        </Loadable>
        {/* 慢提示在骨架层外面：骨架层对读屏隐藏，提示要读得到。位置与原先画在骨架末尾时相同，出现时卡片变高、后面没有别的区块要让 */}
        <Appear>{load.slow && <SlowHint key="slow" slow />}</Appear>
      </Card>

      {dialogs}
    </div>
  );
}

/**
 * 表格上方的一行更新进度，取排在最前的那个更新任务。进度约 100 ms 一次，只让这一小块跟着重渲染。
 * 任务入队时淡入、全部结束时淡出并让出这一行；换成下一个任务只是原位换标题与进度。
 */
function UpdateProgress({ instanceId }: { instanceId: string }) {
  const task = useLauncherSelector((s) => s.tasks.find((t) => isPendingModUpdate(t, instanceId)));
  return (
    <Appear>
      {task !== undefined && (
        <span key="task" className={styles.modTask}>
          <ProgressBar
            value={isStartedTask(task) ? task.progress : 0}
            tone={task.status === "paused" ? "warn" : "accent"}
            size="sm"
            track={progressTrack(task)}
            label={task.title}
          />
          <span className={styles.ellipsis}>{task.title}</span>
        </span>
      )}
    </Appear>
  );
}

/**
 * 表格的读取占位，照真表的几何画：同样的表头与表头文字、同一套列模板、同样的行高与单元格内边距，左侧行内边距与右侧滚动条槽也一样，
 * 换成真表时缩略图、文字行与开关都落在原处。行数取列表骨架的上限，真表多出或少掉的高度落在页面末尾。
 */
function ModTableSkeleton({ columns, tier }: { columns: readonly TableColumn<ModRow>[]; tier: TierName }) {
  const visible = visibleColumns(columns, tier);
  const vars = cssVars({
    "--skeleton-cols": columnTemplate(columns, tier),
    "--skeleton-head": `${HEADER_HEIGHT}px`,
    "--skeleton-row": `${ROW_HEIGHT[tier === "compact" ? "compact" : "regular"]}px`,
  });
  const alignOf = (c: TableColumn<ModRow>) => (c.align === undefined ? "start" : c.align);
  return (
    <div className={styles.tableSkeleton} style={vars}>
      <div className={styles.skeletonHead}>
        {visible.map((c) => (
          <div key={c.key} className={styles.skeletonCell} data-align={alignOf(c)}>
            {/* 全选框的表头要拿到选择状态才画得出，占一个复选框大小的块 */}
            {typeof c.header === "function" ? <Skeleton shape="block" width={18} height={18} radius="xs" /> : c.header}
          </div>
        ))}
      </div>
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <div key={i} className={styles.skeletonRow}>
          {visible.map((c) => (
            <div key={c.key} className={styles.skeletonCell} data-align={alignOf(c)}>
              {skeletonCell(c.key)}
            </div>
          ))}
        </div>
      ))}
    </div>
  );
}

/** 一格骨架照那一列的真实内容画：复选框、缩略图加两行文字、标签、开关、操作按钮。 */
function skeletonCell(key: string): ReactNode {
  switch (key) {
    case "select":
      return <Skeleton shape="block" width={18} height={18} radius="xs" />;
    case "mod":
      return (
        <>
          <Skeleton shape="square" size={40} />
          <span className={styles.skeletonText}>
            <Skeleton shape="text" width="45%" />
            <span className={styles.skeletonSub}>
              <Skeleton shape="text" width="70%" />
            </span>
          </span>
        </>
      );
    case "version":
    case "installed":
    case "author":
      return <Skeleton shape="text" width="70%" />;
    case "source":
      return <Skeleton shape="block" width={64} height={18} radius="xs" />;
    case "enabled":
      return <Skeleton shape="block" width={40} height={24} radius="pill" />;
    case "actions":
      return <Skeleton shape="block" width={66} height={30} radius="sm" />;
    default:
      throw new Error(`Mod 表骨架没有 ${key} 列的画法`);
  }
}
