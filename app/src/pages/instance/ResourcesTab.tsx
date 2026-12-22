// 实例的「资源」标签：资源包、光影与存档数据包，列出工作目录里的包，可启用、停用、调整资源包顺序、切换光影、移至回收站，
// 段头可打开文件夹、添加（去发现页，或从本地选 .zip 与文件夹）。停在这一页时拖进窗口的文件由外壳按内容分流，认出的资源包与光影
// 直接添加到这个实例，存档、数据包与整合包和别的页面一样处理。
//
// 资源包照游戏资源包界面的样子排：启用的在前，越靠上越优先；未启用的在后，按名称。启用一个时它排到最上面，与游戏里选中一样。
// 后端收的是加载顺序（先加载的在前），发出去之前反过来。光影同一时刻最多启用一个，打开一个即关掉原来那个。
//
// 启停、排序、切换光影与移除写的是游戏与光影 Mod 自己的设置文件，开着的游戏退出时会按内存里的状态写回，改了也留不住：本实例，
// 或共用工作目录的另一个不隔离实例在游戏中时禁用这些操作，并用横幅说明。添加只新增文件，游戏开着也照常可用。
//
// 开关点下即按目标状态画（乐观值），写完由列表重读接手；写失败时列表照盘上重读，开关退回原位并弹通知。几次连点依次排队写，
// 每次写的都是点下那一刻的完整列表，最后一次为准。
//
// 平台来源与更新：实例页打开时与 Mod 一样查一次（pack-updates:<id>，页面传进来），按文件哈希认出各包来自哪个平台的哪一版，
// 认不出的只是没有更新信息。检查结果带着它查过哪些文件，列表里有没查过的（玩家在资源管理器里放进来的）就再查一次，
// 免得把还没查过的说成认不出。有新版本的行标「可更新到 x」并给「更新」，卡头的「检查更新」此时换成「全部更新 · N」；更新与发现页
// 安装同一条任务，旧文件移至回收站、启用列表与光影设置改指新文件。同一工程并排放着几份时，后端只在更新会换下的那几份上给新版本，
// 其余几行不标；结果带着检查时各份启用着没有，与列表对不上（在这一页启停，或在游戏里换过）也再查一次。工程的几份（或唯一
// 一份）都是共用目录的别的实例在用的，装新版本一份都换不下：其中一行（启用着的，都没启用时最新的那份）标「可另装 x」、给「另装」，
// 点了先确认，不算更新，不进「全部更新」与标签上的计数。行菜单的「查看详情」到发现页打开这个工程并选好当前实例，换版本在那里选。

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Icon, type IconName } from "../../art/Icon";
import { hueOf } from "../../art/illustrations/seed";
import { packIconUrl } from "../../art/iso/catalog";
import { ACTION_ERROR } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes } from "../../domain/format";
import { recognizedLoader } from "../../domain/rules";
import { useReflow } from "../../lib/reflow";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { errorRecord } from "../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useInstanceContent, useInstancePacks, type InstancePacksDto, type ListedResourcePackDto, type ListedShaderPackDto, type PackKindDto, type PackOriginDto, type PackUpdatesDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import { sharedWorkingDirGame } from "../../state/selectors";
import { packProjectKey, packProjectsBeingInstalled } from "../../state/tasks";
import { Appear } from "../../ui/Appear";
import { Banner, BannerSlot } from "../../ui/Banner";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import type { MenuEntry, MenuItem } from "../../ui/Menu";
import { MenuButton } from "../../ui/MenuButton";
import { MoreMenu } from "../../ui/MoreMenu";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Thumb } from "../../ui/Thumb";
import { Toggle } from "../../ui/Toggle";
import { Tooltip } from "../../ui/Tooltip";
import { OVERVIEW_COPY, RESOURCES_COPY, RESOURCES_LOCK_REASON } from "./copy";
import { DataPacksModal } from "./DataPacksModal";
import styles from "./instance.module.css";
import type { InstanceOps } from "./ops";
import { sortWorlds, updatablePacks, worldsPlaceholder, WORLDS_PREVIEW } from "./model";
import { FolderButton, loadableView, ModuleError, SlowHint, useModuleView } from "./parts";
import { useWorldOps, worldRef, type WorldRef } from "./WorldBackupsModal";

export interface ResourcesTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  /** 资源包与光影的平台来源与可更新项，实例页打开时就查（标签上的「N 更新」也用它）。 */
  updates: ResourceResult<PackUpdatesDto>;
}

const NETWORK_FAILED = "network_failed";

/** 来源与更新落到各行时用的东西，两张卡共用。 */
interface UpdatesView {
  /** 按 originKey 认出的来源；检查还没回来或失败时为 null。 */
  origins: ReadonlyMap<string, PackOriginDto> | null;
  /** 认不出来源时为什么：检查还在进行（第一次查、点了「检查更新」或出现了新文件在重查）、检查失败，或查过了就是认不出。 */
  originMissing: string;
  /** 玩家点了「检查更新」、结果还没回来。 */
  checking: boolean;
  /** 安装任务排队或进行中的工程（packProjectKey）。 */
  installing: ReadonlySet<string>;
  onCheck(): void;
  onUpdate(origins: readonly PackOriginDto[]): void;
  /** 换不下旧文件的那一行（keeps_current）：确认之后另装一份新版本。 */
  onAlongside(origin: PackOriginDto): void;
  onDetails(origin: PackOriginDto): void;
}

function originKey(kind: PackKindDto, fileName: string): string {
  return `${kind}|${fileName}`;
}

function originOf(view: UpdatesView, kind: PackKindDto, fileName: string): PackOriginDto | undefined {
  return view.origins === null ? undefined : view.origins.get(originKey(kind, fileName));
}

function isInstalling(view: UpdatesView, origin: PackOriginDto): boolean {
  return view.installing.has(packProjectKey(origin.platform, origin.project_id));
}

/** 读到之前每张卡占位的行数：资源包按实例列表里的数目，光影不知道有几个，按一行。 */
const SHADER_PLACEHOLDER_ROWS = 1;

interface PackLock {
  /** 启停、排序、切换光影与移除此刻不能做的原因。 */
  edit: string | undefined;
  /** 添加此刻不能做的原因：只看实例有没有被别的任务占着，游戏开着不挡。 */
  add: string | undefined;
  /** 横幅：本实例在游戏中，或共用工作目录的那个实例在游戏中；实例被任务占着时由头图与概览说明，这里不另挂横幅。 */
  banner: { kind: "running" } | { kind: "shared"; by: string } | null;
}

function usePackLock(inst: InstanceSummary, ops: InstanceOps): PackLock {
  const shared = useLauncherSelector((s) => sharedWorkingDirGame(s, inst));
  const add = ops.work === null ? undefined : RESOURCES_LOCK_REASON.work[ops.work];
  if (add !== undefined) return { edit: add, add, banner: null };
  if (ops.busy) return { edit: RESOURCES_LOCK_REASON.running, add, banner: { kind: "running" } };
  if (shared !== null) return { edit: RESOURCES_LOCK_REASON.shared(shared), add, banner: { kind: "shared", by: shared } };
  return { edit: undefined, add, banner: null };
}

/** 登记这一页收拖进来的资源包与光影。只登记一次，锁经 ref 取最新的：实例状态一变就重登的话，拖动途中接收方会换人。 */
function usePackDrop(id: string, lock: string | undefined) {
  const { registerPackDrop } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const lockRef = useRef(lock);
  useLayoutEffect(() => {
    lockRef.current = lock;
  });
  useEffect(
    () =>
      registerPackDrop({
        lockReason: () => lockRef.current,
        onDrop: (paths) => void run(() => actions.addLocalPacks(id, paths), ACTION_ERROR.addPack),
      }),
    [actions, id, registerPackDrop, run],
  );
}

/** 来源检查会查的包：文件夹形式的不算哈希、从不在查过之列。按 originKey 记。 */
function checkablePacks(data: InstancePacksDto): Set<string> {
  return new Set([
    ...data.resource_packs.filter((p) => !p.is_dir).map((p) => originKey("resource_pack", p.file_name)),
    ...data.shader_packs.filter((p) => !p.is_dir).map((p) => originKey("shader", p.file_name)),
  ]);
}

/**
 * 同一工程并排放着几份时，检查结果只在更新会换下的那几份上给新版本，换哪几份看游戏设置里启用着谁（启用着的，一份都没启用时
 * 最新的那份）。结果里带着检查时各份启用着没有，这里与此刻的列表比：这几份里有一份对不上，就是检查之后启停换过（在这一页，
 * 或在游戏里），「更新」该挪到另一行。
 */
function sideBySideSwitched(list: InstancePacksDto, origins: readonly PackOriginDto[]): boolean {
  const enabled = new Set([
    ...list.resource_packs.filter((p) => p.load_order !== null).map((p) => originKey("resource_pack", p.file_name)),
    ...list.shader_packs.filter((p) => p.active).map((p) => originKey("shader", p.file_name)),
  ]);
  const sameProject = (a: PackOriginDto, b: PackOriginDto) => a.kind === b.kind && a.platform === b.platform && a.project_id === b.project_id;
  return origins.some((o) => origins.some((other) => other !== o && sameProject(o, other)) && o.enabled !== enabled.has(originKey(o.kind, o.file_name)));
}

/**
 * 来源是按检查那一刻文件夹里的文件查的，列表却在每次切到这一页时重读：玩家在资源管理器里放进的新包会出现在列表里，却不在
 * 检查结果查过的文件里，按「认不出」说是错的。列表里有没查过的文件就再查一次（与「检查更新」同一份，后台重读，已在查时不重发）；
 * 为它重查过、回来仍不在查过之列的（后端读不出名字的那种）不再为它重查，免得一直查下去。同一工程并排的几份里启用着的与检查时
 * 不一样（在这一页启停，或在游戏里换过，打开实例页之后、第一次进这一页之前换的也算）也再查一次，「可更新到」与「更新」跟着挪到
 * 会被换下的那一行；每读一次列表只为这个重查一次：列表没重读、检查之后游戏里又换过时，重查多少次也对不上这份旧列表。只在这两种
 * 时候查：这一查要算全部包的哈希、问平台。
 */
function useRecheckNewPacks(packs: ResourceResult<InstancePacksDto>, updates: ResourceResult<PackUpdatesDto>) {
  const list = packs.status === "ready" ? packs.data : null;
  const settled = updates.status === "ready" && !updates.refreshing ? updates.data : null;
  const { refresh } = updates;
  const asked = useRef(new Set<string>());
  const switchedFor = useRef<InstancePacksDto | null>(null);
  useEffect(() => {
    if (list === null || settled === null) return;
    const checked = new Set(settled.checked.map((c) => originKey(c.kind, c.file_name)));
    for (const key of asked.current) if (checked.has(key)) asked.current.delete(key);
    const unchecked = [...checkablePacks(list)].filter((key) => !checked.has(key) && !asked.current.has(key));
    const switched = switchedFor.current !== list && sideBySideSwitched(list, settled.origins);
    if (unchecked.length === 0 && !switched) return;
    for (const key of unchecked) asked.current.add(key);
    if (switched) switchedFor.current = list;
    refresh();
  }, [list, settled, refresh]);
}

/** 点下开关、换了顺序之后、列表重读回来之前按它画；只对记下时的那份列表有效。 */
interface Optimistic {
  base: InstancePacksDto | null;
  /** 启用的资源包，按显示顺序（越靠前越优先）。 */
  enabled?: readonly string[];
  /** 当前光影；null 为关闭。 */
  shader?: string | null;
}

/** 启用的资源包按显示顺序：加载顺序大的（后加载、更优先）在前。 */
function enabledByPriority(packs: readonly ListedResourcePackDto[]): string[] {
  return packs
    .filter((p) => p.load_order !== null)
    .sort((a, b) => (b.load_order as number) - (a.load_order as number))
    .map((p) => p.file_name);
}

function packMeta(pack: { description: string | null; is_dir: boolean; size_bytes: number }): string {
  if (pack.description !== null) return pack.description;
  const size = formatBytes(pack.size_bytes);
  return pack.is_dir ? RESOURCES_COPY.folderMeta(size) : size;
}

export function ResourcesTab({ inst, queryId, ops, updates }: ResourcesTabProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const { go } = useNav();
  const { confirm } = useShell();
  const packs = useInstancePacks(queryId);
  const updatesView = useUpdatesView(inst.id, updates, (origin) =>
    go({ page: "discover", kind: origin.kind === "resource_pack" ? "resourcepack" : "shader", forInstance: inst.id, open: { platform: origin.platform, projectId: origin.project_id } }),
  );
  const lock = usePackLock(inst, ops);
  const id = inst.id;
  usePackDrop(id, lock.add);
  useRecheckNewPacks(packs, updates);
  // 横幅插拔、列表长短变化时下面的卡片滑过去而不是跳过去
  const stackRef = useReflow<HTMLDivElement>();

  // 玩家可能刚在资源管理器里动过这两个文件夹：切到这一页就重读一次，等第一帧画出来之后再发（同 Mod 页）。
  // 挂载时已有读取在路上就不排
  const { refresh } = packs;
  const reading = packs.status === "loading" || (packs.status === "ready" && packs.refreshing);
  const readingRef = useRef(reading);
  useLayoutEffect(() => {
    readingRef.current = reading;
  });
  useEffect(() => {
    if (queryId === null || readingRef.current) return;
    let timer: ReturnType<typeof setTimeout> | null = null;
    const frame = requestAnimationFrame(() => {
      timer = setTimeout(refresh, 0);
    });
    return () => {
      cancelAnimationFrame(frame);
      if (timer !== null) clearTimeout(timer);
    };
  }, [queryId, refresh]);

  const data = packs.status === "ready" ? packs.data : null;
  const [optimistic, setOptimistic] = useState<Optimistic>({ base: null });
  const writes = useRef<Promise<unknown>>(Promise.resolve());
  const inFlight = useRef(0);
  // 列表换了一份就以盘上为准；还有写在排队时留着，免得几次连点之间先退回中间状态再跳过去
  useEffect(() => {
    if (data !== null && inFlight.current === 0) setOptimistic((o) => (o.base === null || o.base === data ? o : { base: null }));
  }, [data]);
  const current = optimistic.base === data ? optimistic : { base: data };

  /** 排队写一次；失败时没有别的写在排队就丢掉乐观值，列表已照盘上重读。 */
  const write = (next: Omit<Optimistic, "base">, work: () => Promise<void>, title: string) => {
    setOptimistic({ ...current, ...next, base: data });
    inFlight.current += 1;
    writes.current = writes.current.then(async () => {
      const outcome = await run(work, title);
      inFlight.current -= 1;
      if (!outcome.ok && inFlight.current === 0) setOptimistic({ base: null });
    });
  };

  const enabled = data === null ? [] : current.enabled !== undefined ? current.enabled : enabledByPriority(data.resource_packs);
  const activeOnDisk = data === null ? undefined : data.shader_packs.find((p) => p.active);
  const activeShader = current.shader !== undefined ? current.shader : activeOnDisk === undefined ? null : activeOnDisk.file_name;

  const setEnabled = (next: readonly string[], title: string) => write({ enabled: next }, () => actions.setResourcePacks(id, [...next].reverse()), title);
  const toggleResource = (name: string, on: boolean) => setEnabled(on ? [name, ...enabled.filter((n) => n !== name)] : enabled.filter((n) => n !== name), ACTION_ERROR.togglePack);
  const move = (name: string, by: -1 | 1) => {
    const at = enabled.indexOf(name);
    const to = at + by;
    if (at < 0 || to < 0 || to >= enabled.length) throw new Error(`资源包 ${name} 不能从第 ${at} 位移到第 ${to} 位`);
    const next = [...enabled];
    [next[at], next[to]] = [next[to], next[at]];
    setEnabled(next, ACTION_ERROR.reorderPack);
  };
  const toggleShader = (name: string, on: boolean) => {
    const next = on ? name : null;
    write({ shader: next }, () => actions.selectShader(id, next), ACTION_ERROR.selectShader);
  };
  const remove = (kind: PackKindDto, pack: { file_name: string; size_bytes: number }) => {
    void (async () => {
      const ok = await confirm({
        title: RESOURCES_COPY.removeTitle(pack.file_name),
        tone: "danger",
        confirmLabel: RESOURCES_COPY.removeConfirm,
        body: <p>{RESOURCES_COPY.removeBody(pack.file_name, formatBytes(pack.size_bytes))}</p>,
      });
      if (ok) await run(() => actions.removePack(id, kind, pack.file_name), ACTION_ERROR.removePack);
    })();
  };

  return (
    <div ref={stackRef} className={styles.stack}>
      <BannerSlot>
        {lock.banner !== null && (
          <Banner key="lock" tone="info" title={lock.banner.kind === "running" ? RESOURCES_COPY.bannerRunning : RESOURCES_COPY.bannerShared(lock.banner.by)}>
            {lock.banner.kind === "running" ? RESOURCES_COPY.bannerRunningBody : RESOURCES_COPY.bannerSharedBody}
          </Banner>
        )}
      </BannerSlot>
      {packs.status === "error" ? (
        <Card>
          <ModuleError title={RESOURCES_COPY.loadError} error={packs.error} onRetry={packs.reload} />
        </Card>
      ) : (
        <>
          <ResourcePackCard
            inst={inst}
            ops={ops}
            packs={packs}
            lock={lock}
            updates={updatesView}
            enabled={enabled}
            onToggle={toggleResource}
            onMove={move}
            onRemove={(p) => remove("resource_pack", p)}
          />
          <ShaderPackCard
            inst={inst}
            ops={ops}
            packs={packs}
            lock={lock}
            updates={updatesView}
            active={activeShader}
            onToggle={toggleShader}
            onRemove={(p) => remove("shader", p)}
          />
        </>
      )}
      <DataPacksCard inst={inst} queryId={queryId} ops={ops} />
    </div>
  );
}

function DataPacksCard({ inst, queryId, ops }: Pick<ResourcesTabProps, "inst" | "queryId" | "ops">) {
  const { go } = useNav();
  const content = useInstanceContent(queryId);
  const load = useModuleView(content);
  const worldOps = useWorldOps(inst, ops);
  const [expanded, setExpanded] = useState(false);
  // 关闭时保留存档，退场期间弹窗仍显示原来的标题与数据包。
  const [selected, setSelected] = useState<WorldRef | null>(null);
  const [open, setOpen] = useState(false);
  const placeholder = worldsPlaceholder(inst.worldCount);
  const skeleton = placeholder.kind === "empty" ? (
    <div className={styles.emptySkeleton}>
      <Skeleton shape="square" size={64} />
      <span className={styles.emptySkeletonTitle}><Skeleton shape="text" width={96} /></span>
      <span className={styles.emptySkeletonBody}><Skeleton shape="text" width={220} /></span>
    </div>
  ) : (
    <>
      <RowSkeletons rows={placeholder.rows} />
      {placeholder.foot && <div className={styles.cardFoot}><Skeleton shape="block" width={112} height={30} radius="sm" /></div>}
    </>
  );

  return (
    <Card>
      <CardHeader
        icon="datapack"
        title={RESOURCES_COPY.dataPackTitle}
        subtitle={RESOURCES_COPY.dataPackSubtitle}
        level={2}
        actions={
          <Button size="sm" icon="compass" onClick={() => go({ page: "discover", kind: "datapack", forInstance: inst.id })}>
            {RESOURCES_COPY.findDataPacks}
          </Button>
        }
      />
      <Loadable view={loadableView(load.view)} skeleton={skeleton}>
        {() => {
          if (content.status === "loading") throw new Error("加载门已放行，存档查询却还在加载");
          if (content.status === "error") return <ModuleError title={OVERVIEW_COPY.worldsError} error={content.error} onRetry={content.reload} />;
          const worlds = sortWorlds(content.data.worlds);
          if (worlds.length === 0) return <EmptyState compact scene="map" title={OVERVIEW_COPY.worldsEmptyTitle} body={RESOURCES_COPY.noWorldsBody} />;
          const shown = expanded ? worlds : worlds.slice(0, WORLDS_PREVIEW);
          return (
            <>
              <List aria-label={RESOURCES_COPY.dataPackTitle}>
                {shown.map((world) => {
                  const ref = worldRef(world);
                  return (
                    <ListRow
                      key={ref.dir}
                      title={ref.name}
                      meta={ref.name === ref.dir ? undefined : ref.dir}
                      leading={<Thumb url={null} kind="datapack" hue={hueOf(ref.dir)} size={40} />}
                      trailing={
                        <Button
                          size="sm"
                          aria-label={RESOURCES_COPY.manageDataPacksLabel(ref.dir)}
                          onClick={() => {
                            setSelected(ref);
                            setOpen(true);
                          }}
                        >
                          {RESOURCES_COPY.manageDataPacks}
                        </Button>
                      }
                    />
                  );
                })}
              </List>
              {worlds.length > WORLDS_PREVIEW && (
                <div className={styles.cardFoot}>
                  <Button variant="ghost" size="sm" aria-expanded={expanded} onClick={() => setExpanded((v) => !v)}>
                    {expanded ? OVERVIEW_COPY.collapse : OVERVIEW_COPY.expandWorlds(worlds.length - WORLDS_PREVIEW)}
                  </Button>
                </div>
              )}
            </>
          );
        }}
      </Loadable>
      <SlowHint slow={load.slow} />
      {selected !== null && <DataPacksModal key={selected.dir} inst={inst} world={selected} open={open} onClose={() => setOpen(false)} ops={ops} worldOps={worldOps} />}
    </Card>
  );
}

/**
 * 来源与更新：结果按文件认好，「检查更新」是玩家主动发起的，查完没有更新要告诉一声，离线要说清楚（同 Mod 页）。
 * 更新照安装排任务，排上之后到任务结束这一行的「更新」转圈；装好后文件列表与来源一起重读，旧文件那一行随之消失。
 */
function useUpdatesView(id: string, updates: ResourceResult<PackUpdatesDto>, onDetails: (origin: PackOriginDto) => void): UpdatesView {
  const actions = useLauncherActions();
  const run = useRunner();
  const { confirm } = useShell();
  const [checking, setChecking] = useState(false);
  useEffect(() => {
    if (!checking) return;
    if (updates.status === "ready" && !updates.refreshing) {
      setChecking(false);
      if (updatablePacks(updates.data.origins).length === 0) actions.toast("info", RESOURCES_COPY.noUpdates);
    } else if (updates.status === "error") {
      setChecking(false);
      if (errorRecord(updates.error).code === NETWORK_FAILED) actions.toast("warning", RESOURCES_COPY.offlineCheck);
      else void run(() => Promise.reject(updates.error), ACTION_ERROR.checkPackUpdates);
    }
  }, [actions, checking, run, updates]);
  // 只订阅工程名单：任务进度约 100 ms 一次，名单不变，两张卡不跟着重渲染
  const installingKeys = useLauncherSelector((s) => [...packProjectsBeingInstalled(s.tasks, id)].sort(), shallowArrayEqual);
  const installing = useMemo(() => new Set(installingKeys), [installingKeys]);
  const data = updates.status === "ready" ? updates.data.origins : null;
  const origins = useMemo(() => (data === null ? null : new Map(data.map((o) => [originKey(o.kind, o.file_name), o]))), [data]);
  return {
    origins,
    originMissing:
      updates.status === "loading" || updates.refreshing ? RESOURCES_COPY.originPending : updates.status === "error" ? RESOURCES_COPY.originCheckFailed : RESOURCES_COPY.originUnknown,
    checking: checking || updates.status === "loading" || updates.refreshing,
    installing,
    onCheck: () => {
      setChecking(true);
      updates.reload();
    },
    onUpdate: (picked) => void run(() => actions.updatePacks(id, picked), ACTION_ERROR.install),
    onAlongside: (origin) => {
      if (origin.latest === null) throw new Error(`${origin.file_name} 没有可另装的新版本`);
      const { latest } = origin;
      void (async () => {
        const ok = await confirm({
          title: RESOURCES_COPY.alongsideTitle(origin.title === null ? origin.file_name : origin.title, latest.version_number),
          tone: "primary",
          confirmLabel: RESOURCES_COPY.alongsideConfirm,
          body: <p>{RESOURCES_COPY.alongsideBody(origin.file_name)}</p>,
        });
        if (ok) await run(() => actions.updatePacks(id, [origin]), ACTION_ERROR.install);
      })();
    },
    onDetails,
  };
}

interface CardProps {
  inst: InstanceSummary;
  ops: InstanceOps;
  packs: ResourceResult<InstancePacksDto>;
  lock: PackLock;
  updates: UpdatesView;
}

/**
 * 卡头的「检查更新」：平时只是图标按钮，这张卡里有可更新的行时换成带字的「全部更新 · N」。它排在卡头按钮的最左，变宽只往
 * 空处长，右边的按钮不被挤动。N 按工程计，并排几份都会被换下的只算一个（updatablePacks）。检查一次就是两张卡一起查；
 * 全部更新只排这张卡里的，已在排队的不再排。
 */
function UpdateAllButton({ kind, listed, lock, updates }: { kind: PackKindDto; listed: readonly string[]; lock: PackLock; updates: UpdatesView }) {
  const outdated = updatablePacks(
    listed.flatMap((name) => {
      const origin = originOf(updates, kind, name);
      return origin === undefined ? [] : [origin];
    }),
  );
  const queued = outdated.filter((o) => isInstalling(updates, o));
  const found = outdated.length > 0;
  // 键盘按下「检查更新」后焦点一直在它上面，查到更新时它被换下：把焦点交给换上来的那个，不掉回页面开头
  const slot = useRef<HTMLSpanElement>(null);
  useLayoutEffect(() => {
    if (slot.current === null || !slot.current.contains(document.activeElement)) return;
    const next = slot.current.querySelector<HTMLElement>(":scope > :not([inert]) button");
    if (next === null) throw new Error("「检查更新」与「全部更新」一个都没有画出来");
    next.focus();
  }, [found]);
  return (
    <span ref={slot} className={styles.appearInline}>
      <Appear itemClassName={styles.appearInline}>
        {found ? (
          <Button
            key="update-all"
            size="sm"
            icon="refresh"
            loading={queued.length > 0}
            disabledReason={lock.edit}
            onClick={() => updates.onUpdate(outdated.filter((o) => !isInstalling(updates, o)))}
          >
            <span className={styles.num}>{RESOURCES_COPY.updateAll(outdated.length)}</span>
          </Button>
        ) : (
          <IconButton key="check" size="sm" icon="refresh" label={RESOURCES_COPY.checkUpdates} loading={updates.checking} onClick={updates.onCheck} />
        )}
      </Appear>
    </span>
  );
}

/**
 * 「可更新到 x」，换不下旧文件的行是「可另装 x」：版本号可能很长，放不下截断，悬停看全文，另装的另说明旧文件为什么留着。
 * key 挂在最外层，出入场按它认出是同一个标签。
 */
function UpdateTag({ version, alongside }: { version: string; alongside: boolean }) {
  const label = alongside ? RESOURCES_COPY.alongsideTo(version) : RESOURCES_COPY.updateTo(version);
  return (
    <Tooltip content={alongside ? RESOURCES_COPY.alongsideHint(version) : label}>
      <Tag size="sm" tone="accent" icon="sparkle" className={styles.updateTag}>
        <span className={styles.tagText}>{label}</span>
      </Tag>
    </Tooltip>
  );
}

/** 行的标题：文件名，有新版本时后面跟「可更新到 x」或「可另装 x」，随检查结果晚到淡入。 */
function PackTitle({ fileName, origin }: { fileName: string; origin: PackOriginDto | undefined }) {
  return (
    <span className={styles.rowTitle}>
      <span className={styles.ellipsis}>{fileName}</span>
      <Appear itemClassName={styles.appearInline}>
        {origin !== undefined && origin.latest !== null && <UpdateTag key="update" version={origin.latest.version_number} alongside={origin.keeps_current} />}
      </Appear>
    </span>
  );
}

/** 行尾的「更新」，换不下旧文件的行是「另装」：随检查结果晚到淡入，排上任务后转圈直到任务结束。 */
function UpdateRowButton({ fileName, origin, lock, updates }: { fileName: string; origin: PackOriginDto | undefined; lock: PackLock; updates: UpdatesView }) {
  return (
    <Appear itemClassName={styles.appearInline}>
      {origin !== undefined &&
        origin.latest !== null &&
        (origin.keeps_current ? (
          <Button key="update" size="sm" aria-label={RESOURCES_COPY.alongsideLabel(fileName)} loading={isInstalling(updates, origin)} disabledReason={lock.edit} onClick={() => updates.onAlongside(origin)}>
            {RESOURCES_COPY.alongside}
          </Button>
        ) : (
          <Button key="update" size="sm" aria-label={RESOURCES_COPY.updateLabel(fileName)} loading={isInstalling(updates, origin)} disabledReason={lock.edit} onClick={() => updates.onUpdate([origin])}>
            {RESOURCES_COPY.update}
          </Button>
        ))}
    </Appear>
  );
}

/** 「查看详情」：认出来源才能打开，打不开时说明为什么。 */
function detailsItem(updates: UpdatesView, origin: PackOriginDto | undefined, fileName: string): MenuItem {
  const label = RESOURCES_COPY.viewDetails;
  if (origin !== undefined) return { label, icon: "info", onSelect: () => updates.onDetails(origin) };
  return {
    label,
    icon: "info",
    disabled: true,
    disabledReason: updates.originMissing,
    onSelect: () => {
      throw new Error(`${fileName} 没有认出平台来源，打不开详情`);
    },
  };
}

/** 段头的两个操作：打开文件夹，与带字的「添加」菜单（去发现页，或从本地选压缩包、文件夹）。实例被任务占着时只挡从本地添加，发现页照常能去。 */
function PackActions({ inst, ops, lock, kind }: Omit<CardProps, "packs" | "updates"> & { kind: PackKindDto }) {
  const { go } = useNav();
  const { pickFiles, pickFolder } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const add = async (pick: () => Promise<readonly string[] | null>) => {
    const picked = await run(pick, ACTION_ERROR.addPack);
    if (picked.ok && picked.value !== null) await run(() => actions.addLocalPacks(inst.id, picked.value as readonly string[]), ACTION_ERROR.addPack);
  };
  const pickFolderPack = async () => {
    const folder = await pickFolder("pack");
    return folder === null ? null : [folder];
  };
  const resource = kind === "resource_pack";
  const local = { disabled: lock.add !== undefined, disabledReason: lock.add };
  const items: MenuEntry[] = [
    {
      label: resource ? RESOURCES_COPY.findResource : RESOURCES_COPY.findShader,
      icon: "compass",
      onSelect: () => go({ page: "discover", kind: resource ? "resourcepack" : "shader", forInstance: inst.id }),
    },
    { kind: "group", label: RESOURCES_COPY.addLocal },
    { label: RESOURCES_COPY.addZip, icon: "file", ...local, onSelect: () => void add(() => pickFiles("pack")) },
    { label: RESOURCES_COPY.addFolder, icon: "folder", ...local, onSelect: () => void add(pickFolderPack) },
  ];
  return (
    <>
      <FolderButton ops={ops} target={resource ? "resourcepacks" : "shaderpacks"} label={resource ? RESOURCES_COPY.openResourceFolder : RESOURCES_COPY.openShaderFolder} size="sm" />
      <MenuButton
        items={items}
        placement="bottom-end"
        trigger={(props) => (
          <Button {...props} size="sm" icon="plus">
            {resource ? RESOURCES_COPY.addResource : RESOURCES_COPY.addShader}
          </Button>
        )}
      />
    </>
  );
}

function RowSkeletons({ rows }: { rows: number }) {
  return (
    <div className={styles.packSkeletons}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className={styles.packSkeletonRow}>
          <Skeleton shape="square" size={40} />
          <div className={styles.rowMain}>
            <Skeleton shape="text" lines={2} />
          </div>
        </div>
      ))}
    </div>
  );
}

/** 资源包的上移、下移：未启用的没有顺序可调；已在最上、最下的那一项不言自明，不写原因。 */
function moveItem(label: string, icon: IconName, on: boolean, atEdge: boolean, editReason: string | undefined, onSelect: () => void): MenuItem {
  if (editReason !== undefined) return { label, icon, disabled: true, disabledReason: editReason, onSelect };
  if (!on) return { label, icon, disabled: true, disabledReason: RESOURCES_COPY.moveNeedsEnabled, onSelect };
  return { label, icon, disabled: atEdge, onSelect };
}

function removeItem(lock: PackLock, onSelect: () => void): MenuItem {
  return lock.edit === undefined ? { label: RESOURCES_COPY.remove, icon: "trash", danger: true, onSelect } : { label: RESOURCES_COPY.remove, icon: "trash", danger: true, disabled: true, disabledReason: lock.edit, onSelect };
}

function Note({ children }: { children: string }) {
  return (
    <p className={styles.footNote}>
      <Icon name="info" size={14} />
      {children}
    </p>
  );
}

function ResourcePackCard({
  inst,
  ops,
  packs,
  lock,
  updates,
  enabled,
  onToggle,
  onMove,
  onRemove,
}: CardProps & {
  enabled: readonly string[];
  onToggle(name: string, on: boolean): void;
  onMove(name: string, by: -1 | 1): void;
  onRemove(pack: ListedResourcePackDto): void;
}) {
  const load = useModuleView(packs);
  const data = packs.status === "ready" ? packs.data : null;
  const subtitle = data === null ? null : RESOURCES_COPY.resourceSubtitle(data.resource_packs.length, enabled.length);
  // 设置文件不在时开关与排序都写不进去：原因写在开关上，卡底再说明一次
  const settingsReason = data !== null && !data.resource_settings ? RESOURCES_COPY.resourceSettingsMissing : undefined;
  const editReason = lock.edit !== undefined ? lock.edit : settingsReason;
  return (
    <Card>
      <CardHeader
        icon="resource-pack"
        title={RESOURCES_COPY.resourceTitle}
        subtitle={subtitle}
        level={2}
        actions={
          <>
            <UpdateAllButton kind="resource_pack" listed={data === null ? [] : data.resource_packs.map((p) => p.file_name)} lock={lock} updates={updates} />
            <PackActions inst={inst} ops={ops} lock={lock} kind="resource_pack" />
          </>
        }
      />
      <div className={styles.packsBody}>
        <Loadable view={loadableView(load.view)} skeleton={<RowSkeletons rows={inst.resourcePackCount === null || inst.resourcePackCount === 0 ? 1 : inst.resourcePackCount} />}>
          {() => {
            if (data === null) throw new Error("加载门已放行，资源包列表却还没读到");
            if (data.resource_packs.length === 0)
              return <EmptyState compact scene="compass" title={RESOURCES_COPY.emptyResourceTitle} body={RESOURCES_COPY.emptyBody} />;
            const byName = new Map(data.resource_packs.map((p) => [p.file_name, p]));
            const shown = [
              ...enabled.flatMap((name) => {
                const pack = byName.get(name);
                return pack === undefined ? [] : [pack];
              }),
              ...data.resource_packs.filter((p) => !enabled.includes(p.file_name)),
            ];
            const enabledShown = shown.filter((p) => enabled.includes(p.file_name)).map((p) => p.file_name);
            return (
              <List aria-label={RESOURCES_COPY.resourceTitle}>
                {shown.map((pack) => {
                  const on = enabled.includes(pack.file_name);
                  const at = enabledShown.indexOf(pack.file_name);
                  const origin = originOf(updates, "resource_pack", pack.file_name);
                  return (
                    <ListRow
                      key={pack.file_name}
                      title={<PackTitle fileName={pack.file_name} origin={origin} />}
                      meta={packMeta(pack)}
                      inactive={!on}
                      leading={<Thumb url={pack.icon === null ? null : packIconUrl(pack.icon)} kind="resourcepack" hue={hueOf(pack.file_name)} size={40} />}
                      trailing={
                        <span className={styles.packActions}>
                          <UpdateRowButton fileName={pack.file_name} origin={origin} lock={lock} updates={updates} />
                          <Toggle checked={on} onChange={(next) => onToggle(pack.file_name, next)} ariaLabel={RESOURCES_COPY.toggleLabel(pack.file_name, on)} disabledReason={editReason} />
                          <MoreMenu
                            size="sm"
                            items={[
                              detailsItem(updates, origin, pack.file_name),
                              { kind: "separator" },
                              moveItem(RESOURCES_COPY.moveUp, "arrow-up", on, at === 0, editReason, () => onMove(pack.file_name, -1)),
                              moveItem(RESOURCES_COPY.moveDown, "arrow-down", on, at === enabledShown.length - 1, editReason, () => onMove(pack.file_name, 1)),
                              { kind: "separator" },
                              removeItem(lock, () => onRemove(pack)),
                            ]}
                          />
                        </span>
                      }
                    />
                  );
                })}
              </List>
            );
          }}
        </Loadable>
        <SlowHint slow={load.slow} />
        {data !== null && data.resource_packs.length > 0 && <Note>{settingsReason !== undefined ? settingsReason : RESOURCES_COPY.priorityNote}</Note>}
      </div>
    </Card>
  );
}

function ShaderPackCard({
  inst,
  ops,
  packs,
  lock,
  updates,
  active,
  onToggle,
  onRemove,
}: CardProps & {
  active: string | null;
  onToggle(name: string, on: boolean): void;
  onRemove(pack: ListedShaderPackDto): void;
}) {
  const load = useModuleView(packs);
  const data = packs.status === "ready" ? packs.data : null;
  const subtitle = data === null ? null : RESOURCES_COPY.shaderSubtitle(data.shader_packs.length, data.shader_packs.some((p) => p.file_name === active));
  const settingsReason = data === null || data.shader_settings ? undefined : recognizedLoader(inst) === "vanilla" ? RESOURCES_COPY.shaderVanilla : RESOURCES_COPY.shaderSettingsMissing;
  const editReason = lock.edit !== undefined ? lock.edit : settingsReason;
  return (
    <Card>
      <CardHeader
        icon="shader"
        title={RESOURCES_COPY.shaderTitle}
        subtitle={subtitle}
        level={2}
        actions={
          <>
            <UpdateAllButton kind="shader" listed={data === null ? [] : data.shader_packs.map((p) => p.file_name)} lock={lock} updates={updates} />
            <PackActions inst={inst} ops={ops} lock={lock} kind="shader" />
          </>
        }
      />
      <div className={styles.packsBody}>
        <Loadable view={loadableView(load.view)} skeleton={<RowSkeletons rows={SHADER_PLACEHOLDER_ROWS} />}>
          {() => {
            if (data === null) throw new Error("加载门已放行，光影列表却还没读到");
            if (data.shader_packs.length === 0) return <EmptyState compact scene="compass" title={RESOURCES_COPY.emptyShaderTitle} body={RESOURCES_COPY.emptyBody} />;
            return (
              <List aria-label={RESOURCES_COPY.shaderTitle}>
                {data.shader_packs.map((pack) => {
                  const on = pack.file_name === active;
                  const origin = originOf(updates, "shader", pack.file_name);
                  return (
                    <ListRow
                      key={pack.file_name}
                      title={<PackTitle fileName={pack.file_name} origin={origin} />}
                      meta={packMeta(pack)}
                      inactive={!on}
                      leading={<Thumb url={pack.icon === null ? null : packIconUrl(pack.icon)} kind="shader" hue={hueOf(pack.file_name)} size={40} />}
                      trailing={
                        <span className={styles.packActions}>
                          <UpdateRowButton fileName={pack.file_name} origin={origin} lock={lock} updates={updates} />
                          <Toggle checked={on} onChange={(next) => onToggle(pack.file_name, next)} ariaLabel={RESOURCES_COPY.toggleLabel(pack.file_name, on)} disabledReason={editReason} />
                          <MoreMenu size="sm" items={[detailsItem(updates, origin, pack.file_name), { kind: "separator" }, removeItem(lock, () => onRemove(pack))]} />
                        </span>
                      }
                    />
                  );
                })}
              </List>
            );
          }}
        </Loadable>
        <SlowHint slow={load.slow} />
        {settingsReason !== undefined && <Note>{settingsReason}</Note>}
      </div>
    </Card>
  );
}
