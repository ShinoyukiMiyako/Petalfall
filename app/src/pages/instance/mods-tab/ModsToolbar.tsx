import { motion } from "framer-motion";
import { useCallback, useEffect, useLayoutEffect, useRef } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import { fade } from "../../../lib/motion";
import { useMounted } from "../../../lib/useMounted";
import { useNav, useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import type { ModDependencyReport } from "../../../state/queries/instance";
import { Button } from "../../../ui/Button";
import { IconButton } from "../../../ui/IconButton";
import { LabelSlot } from "../../../ui/LabelSlot";
import { SearchInput } from "../../../ui/SearchInput";
import { SegmentedControl } from "../../../ui/SegmentedControl";
import { LOCK_REASON, MODS_COPY } from "../copy";
import { useHasBisectRecord } from "../crash-tab/useHasBisectRecord";
import { dependentsOf } from "../deps-model";
import styles from "../instance.module.css";
import {
  batchAvailability,
  batchLockAvailability,
  batchRemovalRelations,
  disabledFileName,
  enabledFileName,
  lockableRows,
  lockedRows,
  packModCount,
} from "../model";
import type { InstanceOps } from "../ops";
import { FolderButton } from "../parts";
import type { BatchAction, ModList } from "./useModList";

/** 筛选计数槽的定宽位数：整合包常有一两百个 Mod，按三位数留宽，数字到达或跨位数时分段不变宽。 */
const FILTER_COUNT_DIGITS = 3;
/** 「全部更新 · N」至多按两位数留宽：可更新到三位数极少见，留得更宽会让「检查更新」两侧空出一大截。 */
const UPDATE_COUNT_WIDEST = 99;
/** 批量条「已选 N 个」按三位数留宽，与筛选计数同一口径。 */
const BATCH_COUNT_WIDEST = 999;

interface ModsToolbarProps {
  id: string;
  queryId: string | null;
  ops: InstanceOps;
  list: ModList;
  report: ModDependencyReport | null;
  openPreview(files: ReadonlySet<string> | null): void;
}

export function ModsToolbar({ id, queryId, ops, list, report, openPreview }: ModsToolbarProps) {
  const actions = useLauncherActions();
  const { confirm, registerFind } = useShell();
  const { go } = useNav();
  const run = useRunner();
  const {
    query, setQuery, filter, setFilter, rows, counts, listedCount, outdatedCount,
    modsData, selectedRows, selection: { onChange: setSelected }, toggling, diskName, setRenamed,
    pending, updatingNames, isUpdating, checkLoading, checkUpdates, batchBusy, setBatchBusy, setHoldsInFlight,
  } = list;
  const searchRef = useRef<HTMLInputElement>(null);
  // 工具条与批量操作条互换时新条淡入；页面刚挂上时的那一条不淡入
  const barMounted = useMounted();
  // 批量条卸下时焦点还在条里（点了「取消选择」或批量动作跑完）：被移除的按钮会把焦点扔回页面开头，
  // 键盘用户得从头 Tab 回来。卸下的那一刻记一笔，换上的工具条把焦点接到同一位置的搜索框。
  const focusLeftWithBar = useRef(false);
  const batchBarRef = useCallback((node: HTMLDivElement) => () => {
    focusLeftWithBar.current = node.contains(document.activeElement);
  }, []);
  const lock = ops.modsReason;
  // 检查更新会把反查到的身份回写卷宗，后端照改动 Mod 占住实例：与安装、补全、改名、删除互斥，游戏运行不挡
  const checkReason = ops.work === null ? undefined : LOCK_REASON.work.checkUpdates[ops.work];
  const holdLock = ops.updateHoldReason;

  useEffect(() => registerFind(() => searchRef.current?.focus()), [registerFind]);

  /** 批量动作跑完（成功与否）都清空选择：结果已由通知说明，留着选择容易对着已经变了的行再点一次。 */
  const runBatch = (action: BatchAction, work: () => Promise<void>, errorTitle: string) => {
    setBatchBusy(action);
    void run(work, errorTitle).then(() => {
      setBatchBusy(null);
      setSelected(new Set());
    });
  };

  const batchToggle = (enabled: boolean) => {
    // 已是目标状态的不发：通知里的个数就是真正改了的个数
    const targets = selectedRows.filter((r) => r.enabled !== enabled).map((r) => ({ listed: r.fileName, onDisk: diskName(r) }));
    const base = modsData;
    runBatch(
      enabled ? "enable" : "disable",
      async () => {
        await actions.toggleMods(
          id,
          targets.map((t) => t.onDisk),
          enabled,
        );
        // 与单个启停同一个窗口：重扫回来之前行还按旧文件名画，这期间再操作要按盘上的新名字。个别失败的只进了通知，这里不区分，
        // 重扫回来即作废。不动乐观的开关值：批量条还在，选中项一变成目标状态，刚按下的按钮就换成带原因禁用，焦点随之丢失
        setRenamed((prev) => {
          const names = new Map(prev.base === base ? prev.names : []);
          for (const t of targets) names.set(t.listed, enabled ? enabledFileName(t.onDisk) : disabledFileName(t.onDisk));
          return { base, names };
        });
      },
      ACTION_ERROR.toggleMod,
    );
  };

  /** 批量锁定只对有来源、尚未设置更新检查的做，各锁在自己的当前版本上；取消锁定只对已锁定的做。 */
  const batchSetLocked = (locked: boolean) => {
    const targets = (locked ? lockableRows(selectedRows) : lockedRows(selectedRows)).map((r) => {
      if (r.versionId === null) throw new Error(`${r.fileName} 没有平台来源，不能锁定版本`);
      return { fileName: r.fileName, versionId: r.versionId };
    });
    // 与单个忽略、锁定同一个让位窗口：回来后重读出来的状态标签换文案、变宽变窄
    setHoldsInFlight((n) => n + 1);
    runBatch(
      locked ? "lock" : "unlock",
      () => actions.setModsLocked(id, targets, locked).finally(() => setHoldsInFlight((n) => n - 1)),
      ACTION_ERROR.updateHold,
    );
  };

  const batchRemove = () => {
    const targets = selectedRows;
    void (async () => {
      const relations = batchRemovalRelations(targets, rows);
      const reported = report === null ? null : dependentsOf(report, rows, targets);
      const dependents = reported === null ? relations.dependents : reported;
      const fromPack = packModCount(targets);
      const ok = await confirm({
        title: MODS_COPY.batchRemoveTitle(targets.length),
        tone: "danger",
        confirmLabel: MODS_COPY.removeConfirm,
        body: (
          <div className={styles.confirmBody}>
            <p>
              {MODS_COPY.batchRemoveBody(
                targets.length,
                targets.reduce((sum, r) => sum + r.size, 0),
              )}
            </p>
            {fromPack > 0 && <p>{MODS_COPY.batchRemovePackNote(fromPack)}</p>}
            {dependents.length > 0 && <p>{MODS_COPY.batchRemoveDependents(dependents)}</p>}
            {relations.broughtIn.length > 0 && <p>{MODS_COPY.batchRemoveBroughtIn(relations.broughtIn)}</p>}
          </div>
        ),
      });
      if (!ok) return;
      runBatch(
        "remove",
        () =>
          actions.removeMods(
            id,
            targets.map((r) => ({ fileName: diskName(r), name: r.name })),
          ),
        ACTION_ERROR.removeMod,
      );
    })();
  };

  // 选中的行有启停还没回来时盘上是哪个名字未知，批量动作和开关一样带原因等它
  const batchLock = lock === undefined && selectedRows.some((r) => toggling.has(r.fileName)) ? MODS_COPY.togglePending : lock;
  const batch = selectedRows.length > 0 ? { ...batchAvailability(selectedRows, batchLock, isUpdating), ...batchLockAvailability(selectedRows, holdLock) } : null;
  // 进行中的那个按钮转圈，其余批量按钮在它结束前一并禁用
  const batchBlocked = (action: BatchAction) => batchBusy !== null && batchBusy !== action;
  // 减少动画时只去掉位移与形变，200 ms 的淡入照常保留
  const barFade = barMounted.current ? { opacity: 0 } : false;
  const batchShown = batch !== null;
  useLayoutEffect(() => {
    if (batchShown || !focusLeftWithBar.current) return;
    focusLeftWithBar.current = false;
    searchRef.current?.focus();
  }, [batchShown]);

  const updateLabel = counts.outdated > 0 ? MODS_COPY.updateAll(counts.outdated) : MODS_COPY.checkUpdates;
  // 可更新的个数不会超过列出来的 Mod 数，留宽只留到那里；列表还没读到时不知道有几个，按两位数留
  const updateCountWidest = modsData === null ? UPDATE_COUNT_WIDEST : Math.min(modsData.length, UPDATE_COUNT_WIDEST);
  const hasBisectRecord = useHasBisectRecord(id);
  // 排查期间和查看结论时，即使原实例的 Mod 已被停用，也要能回到排查卡。
  const bisectReason = modsData !== null && counts.enabled < 2 && !hasBisectRecord ? MODS_COPY.bisectRequiresMods : undefined;
  const batchLabel = MODS_COPY.batchSelected(selectedRows.length);

  // 吸顶容器常驻并持有底色，两条互换时只有里面的内容淡入，滚过的表格不会从条下透出来。
  // 吸住时它相对栈的位置随滚动变，不参与让位，否则下一次让位会把它从滚动前的位置滑回来。
  return (
    <div className={styles.toolbar} data-reflow-skip="">
      {batch !== null ? (
        <motion.div key="batch" ref={batchBarRef} className={styles.toolbarRow} data-batch="" initial={barFade} animate={{ opacity: 1, transition: fade.in }}>
          {/* 选中数跨位数时后面的按钮组不挪：按三位数留宽 */}
          <span className={styles.batchCount}>
            <LabelSlot current={batchLabel} options={[batchLabel, MODS_COPY.batchSelected(BATCH_COUNT_WIDEST)]} align="start" />
          </span>
          <div className={styles.batchActions}>
            <Button size="sm" disabled={batchBlocked("enable")} focusableWhenDisabled disabledReason={batch.enable} loading={batchBusy === "enable"} onClick={() => batchToggle(true)}>
              {MODS_COPY.batchEnable}
            </Button>
            <Button size="sm" disabled={batchBlocked("disable")} focusableWhenDisabled disabledReason={batch.disable} loading={batchBusy === "disable"} onClick={() => batchToggle(false)}>
              {MODS_COPY.batchDisable}
            </Button>
            <Button
              size="sm"
              icon="download"
              disabled={batchBlocked("update")}
              focusableWhenDisabled
              // 确认之后勾选项随即都算在更新：别让转圈的按钮中途换成带原因禁用
              disabledReason={batchBusy === "update" ? undefined : batch.update}
              loading={batchBusy === "update"}
              onClick={() => openPreview(new Set(selectedRows.map((r) => r.fileName)))}
            >
              {MODS_COPY.batchUpdate}
            </Button>
            <Button size="sm" disabled={batchBlocked("lock")} focusableWhenDisabled disabledReason={batch.lock} loading={batchBusy === "lock"} onClick={() => batchSetLocked(true)}>
              {MODS_COPY.batchLock}
            </Button>
            <Button size="sm" disabled={batchBlocked("unlock")} focusableWhenDisabled disabledReason={batch.unlock} loading={batchBusy === "unlock"} onClick={() => batchSetLocked(false)}>
              {MODS_COPY.batchUnlock}
            </Button>
            <Button size="sm" variant="danger" icon="trash" disabled={batchBlocked("remove")} focusableWhenDisabled disabledReason={batch.remove} loading={batchBusy === "remove"} onClick={batchRemove}>
              {MODS_COPY.batchRemove}
            </Button>
          </div>
          <Button size="sm" variant="ghost" className={styles.batchClear} onClick={() => setSelected(new Set())}>
            {MODS_COPY.clearSelection}
          </Button>
        </motion.div>
      ) : (
        <motion.div key="tools" className={styles.toolbarRow} initial={barFade} animate={{ opacity: 1, transition: fade.in }}>
          <SearchInput ref={searchRef} value={query} onChange={setQuery} placeholder={MODS_COPY.search} shortcut={["Ctrl", "F"]} size="sm" className={styles.toolSearch} />
          {/* 「不提示更新」常驻：它随忽略、锁定、恢复或列表晚到来去的话，整段插进拔出会把搜索框挤窄、分段左移 */}
          <SegmentedControl
            size="sm"
            value={filter}
            onChange={setFilter}
            ariaLabel={MODS_COPY.filterLabel}
            countDigits={FILTER_COUNT_DIGITS}
            options={[
              { value: "all", label: MODS_COPY.all, count: listedCount(counts.all) },
              { value: "enabled", label: MODS_COPY.enabled, count: listedCount(counts.enabled) },
              { value: "disabled", label: MODS_COPY.disabled, count: listedCount(counts.disabled) },
              { value: "outdated", label: MODS_COPY.outdated, count: outdatedCount },
              { value: "silenced", label: MODS_COPY.silencedFilter, count: listedCount(counts.silenced) },
            ]}
          />
          <div className={styles.toolRight}>
            <IconButton icon="bug" size="sm" variant="secondary" label={MODS_COPY.bisect} disabledReason={bisectReason} onClick={() => go({ page: "instance", id, tab: "crash" })} />
            <FolderButton ops={ops} target="mods" label={MODS_COPY.openFolder} size="sm" variant="secondary" />
            {/* 「检查更新」与「全部更新 · N」是同一个按钮换文案：按 N 可能到的位数留宽，查到更新时左边的文件夹按钮不被挤动；名称直接给当前这条 */}
            <Button
              size="sm"
              icon="refresh"
              aria-label={updateLabel}
              loading={counts.outdated > 0 ? pending.size > 0 || updatingNames.length > 0 : checkLoading}
              disabled={counts.outdated === 0 && queryId === null}
              disabledReason={counts.outdated > 0 ? lock : checkReason}
              onClick={counts.outdated > 0 ? () => openPreview(null) : checkUpdates}
            >
              <LabelSlot current={updateLabel} options={[MODS_COPY.checkUpdates, updateLabel, MODS_COPY.updateAll(updateCountWidest)]} />
            </Button>
            <Button size="sm" icon="plus" onClick={() => go({ page: "discover", kind: "mod", forInstance: id })}>
              {MODS_COPY.addMod}
            </Button>
          </div>
        </motion.div>
      )}
    </div>
  );
}
