import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { ACTION_ERROR, LAUNCH_COPY, TOAST_COPY } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { canPlaceMods } from "../../../domain/local-files";
import { recognizedLoader } from "../../../domain/rules";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { errorRecord } from "../../../state/errors";
import { shallowArrayEqual, useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import { useInstanceMods, useModDependencies, type InstalledMod, type ModUpdatesDto } from "../../../state/queries/instance";
import { useModpackSyncStatus } from "../../../state/queries/modpack";
import type { ResourceResult } from "../../../state/resource";
import { modFilesBeingUpdated } from "../../../state/tasks";
import type { TableSort } from "../../../ui/Table";
import { MODS_COPY } from "../copy";
import {
  adjustModSort,
  enabledFileName,
  filterMods,
  markPackRows,
  modCounts,
  modRows,
  modTotals,
  sortRows,
  type ModFilter,
  type ModRow,
} from "../model";
import { brokenBlockReason } from "../ops";
import { useModuleView } from "../parts";

const NETWORK_FAILED = "network_failed";

export type BatchAction = "enable" | "disable" | "update" | "lock" | "unlock" | "remove";

/**
 * 这个实例此刻收不了拖进来的 .jar 的原因；能收为 undefined。版本信息读不出来时 loader 也落在原版：安装中的说在安装，损坏的说要先修复，
 * 都不说成原版。
 */
function jarLock(inst: InstanceSummary, modsReason: string | undefined): string | undefined {
  if (inst.status === "installing") return modsReason;
  if (recognizedLoader(inst) === null) return brokenBlockReason(inst, LAUNCH_COPY.needsRepair);
  return inst.loader === "vanilla" ? MODS_COPY.vanillaTitle : modsReason;
}

/**
 * 实例页停在哪个标签都用：这个实例收不了 Mod（原版、安装中）时拦下拖进来的 .jar 并说明原因，不让外壳另选一个实例把页面带走。
 * 收得了时不登记，.jar 仍由外壳问放进哪个实例。
 */
export function useJarRefusal(inst: InstanceSummary, modsReason: string | undefined) {
  const { registerJarDrop } = useShell();
  const reason = canPlaceMods(inst) ? undefined : jarLock(inst, modsReason);
  useEffect(() => {
    if (reason === undefined) return;
    return registerJarDrop({
      lockReason: () => reason,
      onDrop: () => {
        throw new Error(`实例收不了 Mod（${reason}），却收到了拖进来的 .jar`);
      },
    });
  }, [reason, registerJarDrop]);
}

/** 登记这一页收 .jar。只登记一次，锁经 ref 取最新的：实例状态一变就重登的话，拖动途中接收方会换人。 */
export function useJarDrop(inst: InstanceSummary, modsReason: string | undefined) {
  const { registerJarDrop } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const id = inst.id;
  const lock = jarLock(inst, modsReason);
  const lockRef = useRef(lock);
  useLayoutEffect(() => {
    lockRef.current = lock;
  });
  useEffect(
    () =>
      registerJarDrop({
        lockReason: () => lockRef.current,
        onDrop: (paths) => void run(() => actions.addLocalMods(id, paths), ACTION_ERROR.addMod),
      }),
    [actions, id, registerJarDrop, run],
  );
}

/**
 * 更新检查按检查那一刻 mods 目录里的文件查，列表却在每次切到这一页时重读：玩家在资源管理器里放进的 .jar 出现在列表里，却不在
 * 检查结果查过的文件里。列表里有没查过的文件就再查一次（与「检查更新」同一份，后台重读，已在查时不重发）；为它重查过、回来仍不在
 * 查过之列的不再为它重查，免得一直查下去。按启用态文件名比：启停只给文件改名，不算新文件。只在这时查：这一查要算哈希、问平台。
 */
function useRecheckNewMods(mods: ResourceResult<InstalledMod[]>, updates: ResourceResult<ModUpdatesDto>) {
  const list = mods.status === "ready" ? mods.data : null;
  const settled = updates.status === "ready" && !updates.refreshing ? updates.data : null;
  const { refresh } = updates;
  const asked = useRef(new Set<string>());
  useEffect(() => {
    if (list === null || settled === null) return;
    const checked = new Set(settled.checked);
    for (const name of asked.current) if (checked.has(name)) asked.current.delete(name);
    const unchecked = list.map((m) => enabledFileName(m.file_name)).filter((name) => !checked.has(name) && !asked.current.has(name));
    if (unchecked.length === 0) return;
    for (const name of unchecked) asked.current.add(name);
    refresh();
  }, [list, settled, refresh]);
}

/**
 * 新算出的行里内容与上一份相同的沿用上一份的对象；一行都没变、顺序也没变时沿用上一份数组。
 * 行里的单元格按引用比对：重扫出一份新列表（每一项都是新对象）时，只有真正变了的行重画。
 */
function shareRows(prev: readonly ModRow[], next: readonly ModRow[]): readonly ModRow[] {
  const byName = new Map(prev.map((r) => [r.fileName, r]));
  let unchanged = prev.length === next.length;
  const shared = next.map((r, i) => {
    const old = byName.get(r.fileName);
    if (old === undefined || !sameRow(old, r)) {
      unchanged = false;
      return r;
    }
    if (prev[i] !== old) unchanged = false;
    return old;
  });
  return unchanged ? prev : shared;
}

/** 两行画出来是否一样。hold 与 update 是每次读回来的新对象，按内容比。 */
function sameRow(a: ModRow, b: ModRow): boolean {
  for (const key of Object.keys(a) as (keyof ModRow)[]) {
    const x = a[key];
    const y = b[key];
    if (x === y) continue;
    if (typeof x !== "object" || typeof y !== "object" || x === null || y === null || JSON.stringify(x) !== JSON.stringify(y)) return false;
  }
  return true;
}

export function useModList(inst: InstanceSummary, queryId: string | null, updates: ResourceResult<ModUpdatesDto>) {
  const id = inst.id;
  const actions = useLauncherActions();
  const run = useRunner();
  const mods = useInstanceMods(queryId);
  useRecheckNewMods(mods, updates);
  const deps = useModDependencies(queryId);
  // 整合包记录只有平台整合包与自托管签名整合包才有；读不出时不标，也不报错：标记只是附加说明，Mod 页照常可用
  const packQueryId = (inst.modpack !== null && inst.modpack.platform !== null) || inst.signedPack === true ? queryId : null;
  const packStatus = useModpackSyncStatus(packQueryId);
  const managed = packStatus.data === undefined ? null : packStatus.data.managed_mods;
  const load = useModuleView(mods);
  const [query, setQuery] = useState("");
  const [filter, setFilter] = useState<ModFilter>("all");
  const [sort, setSort] = useState<TableSort>({ key: "mod", direction: "asc" });
  const [pending, setPending] = useState<ReadonlySet<string>>(new Set());
  const [overrides, setOverrides] = useState<ReadonlyMap<string, boolean>>(new Map());
  const [toggling, setToggling] = useState<ReadonlySet<string>>(new Set());
  // 同一帧里连点两下时 toggling 还没重渲染出来：另记一份同步的，第二下在这里挡住
  const togglingNow = useRef<Set<string>>(new Set());
  // 启停成功后、重扫回来之前，行还是按旧文件名画的，盘上的文件已经改了名：记下新名字，只对记下时的那份列表有效。
  // 否则这期间再点开关或移除，会拿旧名字去调后端：启停对着不存在的旧名是空转（后端照成功返回），移除直接报找不到文件
  const [renamed, setRenamed] = useState<{ base: readonly InstalledMod[] | null; names: ReadonlyMap<string, string> }>({ base: null, names: new Map() });
  const [checking, setChecking] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [batchBusy, setBatchBusy] = useState<BatchAction | null>(null);
  // 忽略、恢复更新还没回来的个数：回来后列表与可更新项都要重读，行的第二行随之换状态标签
  const [holdsInFlight, setHoldsInFlight] = useState(0);

  // 玩家可能刚在资源管理器里动过 mods 目录：页面按标签挂载，切过来就重读一次；回到前台的重读在状态层。
  // 等第一帧画出来之后再发：重读一发出快照就换成「重读中」，经外部订阅同步重渲染整张表。点标签是离散事件，
  // 挂载后的 effect 在第一帧之前同步跑完，这一遍渲染就算进了面板入场的时长，第一帧直接从半透明起步。
  // 挂载时已有读取在路上（第一次打开的初次加载、回到前台刚发出的重读）就不排：读回来的已是此刻盘上的，等到第一帧之后再读是白读一遍。
  // 依赖体检读的是同一个目录，跟着列表一起重读；两者各看各的在途读取
  const { refresh } = mods;
  const { refresh: refreshDeps } = deps;
  const reading = mods.status === "loading" || (mods.status === "ready" && mods.refreshing);
  const depsReading = deps.status === "loading" || (deps.status === "ready" && deps.refreshing);
  const readingRef = useRef(reading);
  const depsReadingRef = useRef(depsReading);
  useLayoutEffect(() => {
    readingRef.current = reading;
    depsReadingRef.current = depsReading;
  });
  useEffect(() => {
    if (queryId === null) return;
    const listDue = !readingRef.current;
    const depsDue = !depsReadingRef.current;
    if (!listDue && !depsDue) return;
    let timer: ReturnType<typeof setTimeout> | null = null;
    // rAF 回调在这一帧绘制之前跑，再排一个任务才落到绘制之后
    const frame = requestAnimationFrame(() => {
      timer = setTimeout(() => {
        if (listDue) refresh();
        if (depsDue) refreshDeps();
      }, 0);
    });
    return () => {
      cancelAnimationFrame(frame);
      if (timer !== null) clearTimeout(timer);
    };
  }, [queryId, refresh, refreshDeps]);

  // 列表换了一份（启停后的重扫）就以磁盘为准，丢掉乐观的开关值。只在一份读到的列表换成另一份时清：
  // 挂载时清一次也会在第一帧之前多引发一遍整表的同步重渲染，而那时还没有任何乐观值
  const modsData = mods.status === "ready" ? mods.data : null;
  const shownData = useRef(modsData);
  useEffect(() => {
    if (modsData === null || modsData === shownData.current) return;
    const replaced = shownData.current !== null;
    shownData.current = modsData;
    if (replaced) setOverrides(new Map());
  }, [modsData]);

  // 标签角标与库卡片读实例摘要，回到前台时的重扫有节流：列表数出来和摘要对不上就补扫一次，不然这一页写 13、角标写 12。
  // 只在数字变了时比对：整合包的列表可以少于摘要，常年对不上也不能每重读一次就扫一次
  const listed = modsData === null ? null : modsData.length;
  const summaryCount = useRef(inst.modCount);
  useLayoutEffect(() => {
    summaryCount.current = inst.modCount;
  });
  useEffect(() => {
    if (listed !== null && listed !== summaryCount.current) void run(() => actions.refreshInstances(), ACTION_ERROR.refreshInstances);
  }, [actions, listed, run]);

  // 「检查更新」是玩家主动发起的：查完没有更新要告诉一声，离线要说清楚
  useEffect(() => {
    if (!checking) return;
    if (updates.status === "ready" && !updates.refreshing) {
      setChecking(false);
      if (updates.data.candidates.length === 0) actions.toast("info", TOAST_COPY.allModsLatest);
    } else if (updates.status === "error") {
      setChecking(false);
      if (errorRecord(updates.error).code === NETWORK_FAILED) actions.toast("warning", MODS_COPY.offlineCheck);
      else void run(() => Promise.reject(updates.error), ACTION_ERROR.updateMods);
    }
  }, [actions, checking, run, updates]);

  // 组合任务跑完之前入队的几项都算在更新中，否则玩家能对同一个文件另起一个单个更新，后跑的那个按旧文件名只会失败。
  // 只订阅文件名单：更新任务的进度约 100 ms 一次，名单不变，整张表不跟着重渲染；摘要行的进度条自己订阅
  const updatingNames = useLauncherSelector((s) => [...modFilesBeingUpdated(s.tasks, id)].sort(), shallowArrayEqual);
  const updatingFiles = useMemo(() => new Set(updatingNames), [updatingNames]);
  // 行对象只在列表、可更新项或乐观开关值变了时重算，重算后内容没变的行沿用上一份：行里的单元格按引用比对，
  // 重读（快照只翻 refreshing）不动任何一行，重扫出一份新列表时也只有真正变了的行重画。
  // 上一份取自上一次提交（committedRows 在 layout effect 里更新）：渲染被丢弃时沿用到的也只是内容相同的对象
  const updatesData = updates.status === "ready" ? updates.data.candidates : null;
  const committedRows = useRef<readonly ModRow[]>([]);
  const rows: readonly ModRow[] = useMemo(() => {
    if (modsData === null) return shareRows(committedRows.current, []);
    const listed = modRows(modsData, updatesData).map((r) => {
      const override = overrides.get(r.fileName);
      return override === undefined ? r : { ...r, enabled: override };
    });
    return shareRows(committedRows.current, managed === null ? listed : markPackRows(listed, managed));
  }, [modsData, updatesData, overrides, managed]);
  useLayoutEffect(() => {
    committedRows.current = rows;
  }, [rows]);
  const counts = modCounts(rows);
  // 列表还没读到时各项计数未知，可更新数还要等更新检查：先占住计数槽，数字到了原位填上，分段不变宽
  const listedCount = (n: number): number | null => (modsData === null ? null : n);
  const outdatedCount = modsData === null || updates.status === "loading" ? null : counts.outdated;
  const shown = useMemo(() => sortRows(filterMods(rows, query, filter), sort), [rows, query, filter, sort]);
  // 选择只作用于当前列出的行：筛选、搜索变了或列表重扫后不再列出的行从选择里剔除。重读失败时列表整个读不出来，不算这些行没了
  const selectedRows = shown.filter((r) => selected.has(r.fileName));
  if (modsData !== null && selectedRows.length !== selected.size) setSelected(new Set(selectedRows.map((r) => r.fileName)));
  const { total, partial } = modTotals(inst, rows.length);
  const shownTotal = mods.status === "ready" ? total : inst.modCount;
  const isUpdating = useCallback((r: ModRow) => pending.has(r.fileName) || updatingFiles.has(enabledFileName(r.fileName)), [pending, updatingFiles]);
  const batchToggling = batchBusy === "enable" || batchBusy === "disable";
  const isToggling = useCallback((r: ModRow) => toggling.has(r.fileName) || (batchToggling && selected.has(r.fileName)), [toggling, batchToggling, selected]);
  const diskName = (r: ModRow): string => {
    if (renamed.base !== modsData) return r.fileName;
    const name = renamed.names.get(r.fileName);
    return name === undefined ? r.fileName : name;
  };

  const checkUpdates = () => {
    setChecking(true);
    updates.reload();
  };

  const clearFilters = useCallback(() => {
    setQuery("");
    setFilter("all");
  }, []);

  const checkLoading = checking || updates.status === "loading" || updates.refreshing;

  // 整合包记录与 Mod 列表各读各的，晚到时「来自整合包」插进第二行；Mod 改动后记录也随之重读。这一段两档都挂让位：
  // 宽档的第二行同样是横排，标签插在前面会把同一行的其余标注推开
  const packArriving = packQueryId !== null && (packStatus.status === "loading" || packStatus.refreshing);

  // 表格的其余属性也在重读时保持原样：重读没改任何一行时整张表不重渲染
  const selection = useMemo(() => ({ selected, onChange: setSelected }), [selected]);
  const onSortChange = useCallback((next: TableSort) => setSort((prev) => adjustModSort(prev, next)), []);

  return {
    mods, deps, modsData, load, rows, shown, counts, listedCount, outdatedCount, total, partial, shownTotal,
    query, setQuery, filter, setFilter, clearFilters, sort, onSortChange, selection, selectedRows,
    pending, setPending, updatingNames, isUpdating, checkUpdates, checkLoading, packArriving,
    toggling, setToggling, togglingNow, isToggling, setOverrides, diskName, setRenamed,
    batchBusy, setBatchBusy, holdsInFlight, setHoldsInFlight,
  };
}

export type ModList = ReturnType<typeof useModList>;
