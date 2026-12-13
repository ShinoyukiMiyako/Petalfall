// 实例的「资源」标签：资源包与光影两张卡，列出工作目录里的包，可启用、停用、调整资源包顺序、切换光影、移至回收站，
// 段头可打开文件夹、去发现页、从本地添加（.zip 或文件夹）。停在这一页时拖进窗口的 .zip 当资源包或光影添加，由后端按内容分辨。
//
// 资源包照游戏资源包界面的样子排：启用的在前，越靠上越优先；未启用的在后，按名称。启用一个时它排到最上面，与游戏里选中一样。
// 后端收的是加载顺序（先加载的在前），发出去之前反过来。光影同一时刻最多启用一个，打开一个即关掉原来那个。
//
// 启停、排序、切换光影与移除写的是游戏与光影 Mod 自己的设置文件，开着的游戏退出时会按内存里的状态写回，改了也留不住：本实例，
// 或共用工作目录的另一个不隔离实例在游戏中时禁用这些操作，并用横幅说明。添加只新增文件，游戏开着也照常可用。
//
// 开关点下即按目标状态画（乐观值），写完由列表重读接手；写失败时列表照盘上重读，开关退回原位并弹通知。几次连点依次排队写，
// 每次写的都是点下那一刻的完整列表，最后一次为准。

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { Icon, type IconName } from "../../art/Icon";
import { hueOf } from "../../art/illustrations/seed";
import { packIconUrl } from "../../art/iso/catalog";
import { ACTION_ERROR } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { formatBytes } from "../../domain/format";
import { useReflow } from "../../lib/reflow";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import { useInstancePacks, type InstancePacksDto, type ListedResourcePackDto, type ListedShaderPackDto, type PackKindDto } from "../../state/queries/instance";
import type { ResourceResult } from "../../state/resource";
import { sharedWorkingDirGame } from "../../state/selectors";
import { Banner, BannerSlot } from "../../ui/Banner";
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
import { Thumb } from "../../ui/Thumb";
import { Toggle } from "../../ui/Toggle";
import { RESOURCES_COPY, RESOURCES_LOCK_REASON } from "./copy";
import styles from "./instance.module.css";
import type { InstanceOps } from "./ops";
import { FolderButton, loadableView, ModuleError, SlowHint, useModuleView } from "./parts";

export interface ResourcesTabProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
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

/** 登记这一页收 .zip。只登记一次，锁经 ref 取最新的：实例状态一变就重登的话，拖动途中接收方会换人。 */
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

export function ResourcesTab({ inst, queryId, ops }: ResourcesTabProps) {
  const actions = useLauncherActions();
  const run = useRunner();
  const { confirm } = useShell();
  const packs = useInstancePacks(queryId);
  const lock = usePackLock(inst, ops);
  const id = inst.id;
  usePackDrop(id, lock.add);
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
            enabled={enabled}
            onToggle={toggleResource}
            onMove={move}
            onRemove={(p) => remove("resource_pack", p)}
          />
          <ShaderPackCard inst={inst} ops={ops} packs={packs} lock={lock} active={activeShader} onToggle={toggleShader} onRemove={(p) => remove("shader", p)} />
        </>
      )}
    </div>
  );
}

interface CardProps {
  inst: InstanceSummary;
  ops: InstanceOps;
  packs: ResourceResult<InstancePacksDto>;
  lock: PackLock;
}

/** 段头的三个操作：打开文件夹、去发现页、从本地添加（压缩包或文件夹）。 */
function PackActions({ inst, ops, lock, kind }: Omit<CardProps, "packs"> & { kind: PackKindDto }) {
  const { go } = useNav();
  const { pickFile, pickFolder } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const add = async (pick: () => Promise<string | null>) => {
    const picked = await run(pick, ACTION_ERROR.addPack);
    if (picked.ok && picked.value !== null) await run(() => actions.addLocalPacks(inst.id, [picked.value as string]), ACTION_ERROR.addPack);
  };
  const items: MenuEntry[] = [
    { label: RESOURCES_COPY.addZip, icon: "file", onSelect: () => void add(() => pickFile("pack")) },
    { label: RESOURCES_COPY.addFolder, icon: "folder", onSelect: () => void add(() => pickFolder("pack")) },
  ];
  const resource = kind === "resource_pack";
  return (
    <>
      <FolderButton ops={ops} target={resource ? "resourcepacks" : "shaderpacks"} label={resource ? RESOURCES_COPY.openResourceFolder : RESOURCES_COPY.openShaderFolder} size="sm" />
      <IconButton
        icon="compass"
        label={resource ? RESOURCES_COPY.findResource : RESOURCES_COPY.findShader}
        size="sm"
        onClick={() => go({ page: "discover", kind: resource ? "resourcepack" : "shader", forInstance: inst.id })}
      />
      <MenuButton
        items={items}
        placement="bottom-end"
        trigger={(props) => <IconButton {...props} icon="plus" label={RESOURCES_COPY.addLocal} size="sm" disabledReason={lock.add} />}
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
        actions={<PackActions inst={inst} ops={ops} lock={lock} kind="resource_pack" />}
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
                  return (
                    <ListRow
                      key={pack.file_name}
                      title={pack.file_name}
                      meta={packMeta(pack)}
                      inactive={!on}
                      leading={<Thumb url={pack.icon === null ? null : packIconUrl(pack.icon)} kind="resourcepack" hue={hueOf(pack.file_name)} size={40} />}
                      trailing={
                        <span className={styles.packActions}>
                          <Toggle checked={on} onChange={(next) => onToggle(pack.file_name, next)} ariaLabel={RESOURCES_COPY.toggleLabel(pack.file_name, on)} disabledReason={editReason} />
                          <MoreMenu
                            size="sm"
                            items={[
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
  const settingsReason = data === null || data.shader_settings ? undefined : inst.loader === "vanilla" ? RESOURCES_COPY.shaderVanilla : RESOURCES_COPY.shaderSettingsMissing;
  const editReason = lock.edit !== undefined ? lock.edit : settingsReason;
  return (
    <Card>
      <CardHeader icon="shader" title={RESOURCES_COPY.shaderTitle} subtitle={subtitle} level={2} actions={<PackActions inst={inst} ops={ops} lock={lock} kind="shader" />} />
      <div className={styles.packsBody}>
        <Loadable view={loadableView(load.view)} skeleton={<RowSkeletons rows={SHADER_PLACEHOLDER_ROWS} />}>
          {() => {
            if (data === null) throw new Error("加载门已放行，光影列表却还没读到");
            if (data.shader_packs.length === 0) return <EmptyState compact scene="compass" title={RESOURCES_COPY.emptyShaderTitle} body={RESOURCES_COPY.emptyBody} />;
            return (
              <List aria-label={RESOURCES_COPY.shaderTitle}>
                {data.shader_packs.map((pack) => {
                  const on = pack.file_name === active;
                  return (
                    <ListRow
                      key={pack.file_name}
                      title={pack.file_name}
                      meta={packMeta(pack)}
                      inactive={!on}
                      leading={<Thumb url={pack.icon === null ? null : packIconUrl(pack.icon)} kind="shader" hue={hueOf(pack.file_name)} size={40} />}
                      trailing={
                        <span className={styles.packActions}>
                          <Toggle checked={on} onChange={(next) => onToggle(pack.file_name, next)} ariaLabel={RESOURCES_COPY.toggleLabel(pack.file_name, on)} disabledReason={editReason} />
                          <IconButton icon="trash" label={RESOURCES_COPY.removeLabel(pack.file_name)} size="sm" disabledReason={lock.edit} onClick={() => onRemove(pack)} />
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
