import { useMemo, useState } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import type { InstanceSummary } from "../../../domain/adapt";
import { useNav, useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { describeError } from "../../../state/errors";
import { useLauncherActions } from "../../../state/launcher";
import type { ModVersionInfo } from "../../../state/queries/discover";
import type { UpdateCandidate } from "../../../state/queries/instance";
import { Appear } from "../../../ui/Appear";
import { DEPS_COPY, MODS_COPY } from "../copy";
import { dependentsOf, depsView, hasDepsFindings, modRelations, type MissingView } from "../deps-model";
import styles from "../instance.module.css";
import { DEPS_IDLE, ModDepsPanel, ModRelationsModal, type DepsBusy } from "../ModDepsPanel";
import { enabledFileName, offersUpdateAfter, removalRelations, type ModRow } from "../model";
import type { InstanceOps } from "../ops";
import { SwitchVersionModal } from "../SwitchVersionModal";
import { UpdatePreviewModal } from "../UpdatePreviewModal";
import { useDependencyRepair } from "../useDependencyRepair";
import type { ModList } from "./useModList";

/** 更新预览一次打开的范围：null 为全部可更新的，否则为批量选中的那几个文件。key 每次打开递增，勾选状态从默认全选重新开始。 */
interface PreviewScope {
  files: ReadonlySet<string> | null;
  key: number;
}

interface ModPanelsOptions {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  list: ModList;
}

export function useModPanels({ inst, queryId, ops, list }: ModPanelsOptions) {
  const id = inst.id;
  const lock = ops.modsReason;
  const actions = useLauncherActions();
  const { confirm } = useShell();
  const { go } = useNav();
  const run = useRunner();
  const {
    deps,
    mods,
    modsData,
    rows,
    isUpdating,
    isToggling,
    diskName,
    setRenamed,
    selection: { onChange: setSelected },
    setPending,
    setBatchBusy,
  } = list;
  const [preview, setPreview] = useState<PreviewScope | null>(null);
  const [previewOpen, setPreviewOpen] = useState(false);
  const [depsBusy, setDepsBusy] = useState<DepsBusy>(DEPS_IDLE);
  const repairDeps = useDependencyRepair(inst.id);
  // 关上时保留这一行，弹窗照着它播完退场
  const [relationsRow, setRelationsRow] = useState<ModRow | null>(null);
  const [relationsOpen, setRelationsOpen] = useState(false);
  // 同上：关上时保留这一行播完退场。key 每次打开递增，选中项从当前版本重新开始
  const [switchTarget, setSwitchTarget] = useState<{ row: ModRow; key: number } | null>(null);
  const [switchOpen, setSwitchOpen] = useState(false);

  // 重读期间沿用上一份体检；读取失败只在列表读到时说：列表也读不出来时表格卡已经在原位报错
  const report = deps.status === "ready" ? deps.data : null;
  const depsData = useMemo(() => (report === null ? null : depsView(report, rows)), [report, rows]);
  const depsError = deps.status === "error" ? describeError(deps.error) : null;
  const depsPanelShown = depsData !== null ? hasDepsFindings(depsData) : depsError !== null && mods.status === "ready";
  // 孤儿有启停尚未完成时盘上是哪个名字未知，「移除这些前置」与行内移除、批量移除一样带原因等它回来
  const orphansLock = lock === undefined && depsData !== null && depsData.orphans.some(isToggling) ? MODS_COPY.togglePending : lock;

  const remove = (r: ModRow) => {
    void (async () => {
      const relations = removalRelations(r, rows);
      // 体检读到时「以此 Mod 为前置」按 jar 里声明的依赖算，本地文件与整合包里的 Mod 也算得上；没读到时沿用卷宗记的带入关系
      const reported = report === null ? null : dependentsOf(report, rows, [r]);
      const dependents = reported === null ? relations.dependents : reported;
      const fileName = diskName(r);
      const ok = await confirm({
        title: MODS_COPY.removeTitle(r.name),
        tone: "danger",
        confirmLabel: MODS_COPY.removeConfirm,
        body: (
          <div className={styles.confirmBody}>
            <p>{MODS_COPY.removeBody(fileName, r.size)}</p>
            {r.pack !== null && <p>{MODS_COPY.removePackNote}</p>}
            {relations.broughtIn.length > 0 && <p>{MODS_COPY.removeBroughtIn(relations.broughtIn)}</p>}
            {dependents.length > 0 && <p>{MODS_COPY.removeDependents(dependents)}</p>}
          </div>
        ),
      });
      if (ok) await run(() => actions.removeMod(id, fileName, r.name), ACTION_ERROR.removeMod);
    })();
  };

  const openPreview = (files: ReadonlySet<string> | null) => {
    setPreview((p) => ({ files, key: p === null ? 0 : p.key + 1 }));
    setPreviewOpen(true);
  };
  // 已在排队或进行中更新的不再列：可更新项要等那次更新跑完才重取，列进来就会给同一个文件再排一次
  const previewRows =
    preview === null ? [] : rows.filter((r) => r.update !== null && !isUpdating(r) && (preview.files === null || preview.files.has(r.fileName)));
  const confirmPreview = (picked: readonly UpdateCandidate[]) => {
    setPreviewOpen(false);
    const files = rows.filter((r) => picked.some((c) => c.file_name === enabledFileName(r.fileName))).map((r) => r.fileName);
    const batch = preview !== null && preview.files !== null;
    // 只增减这一批：单个更新可能还在查可更新项，它的转圈归它自己结束
    setPending((p) => new Set([...p, ...files]));
    if (batch) setBatchBusy("update");
    void run(() => actions.updateAllMods(id, picked), ACTION_ERROR.updateMods).then(() => {
      setPending((p) => {
        const next = new Set(p);
        for (const f of files) next.delete(f);
        return next;
      });
      if (!batch) return;
      setBatchBusy(null);
      setSelected(new Set());
    });
  };

  const openRelations = (r: ModRow) => {
    setRelationsRow(r);
    setRelationsOpen(true);
  };

  const openSwitch = (r: ModRow) => {
    setSwitchTarget((prev) => ({ row: r, key: prev === null ? 0 : prev.key + 1 }));
    setSwitchOpen(true);
  };

  const confirmSwitch = (version: ModVersionInfo, listed: readonly ModVersionInfo[]) => {
    if (switchTarget === null) throw new Error("更换版本的弹窗没有对应的行");
    const r = switchTarget.row;
    setSwitchOpen(false);
    // 锁在当前版本上的锁定会跟到换上的版本；忽略更新的本来就不提示。只有没设置的才需要提示可以锁定
    const offerLock = r.hold === null && offersUpdateAfter(version, listed);
    const change = { fileName: enabledFileName(r.fileName), name: r.name, from: r.version === null ? MODS_COPY.versionUnknown : r.version, version, offerLock };
    void run(() => actions.switchModVersion(id, change), ACTION_ERROR.switchModVersion);
  };

  /** 依赖检查卡上的「启用」：只启用挑出的那一份停用的提供方（见 depsView），与批量启用同一条命令。 */
  const enableProvider = (missing: MissingView) => {
    if (missing.enable === null) throw new Error(`缺少的 ${missing.id} 没有停用的提供方可启用`);
    const targets = [{ listed: missing.enable.fileName, onDisk: diskName(missing.enable) }];
    const base = modsData;
    setDepsBusy((b) => ({ ...b, enabling: new Set(b.enabling).add(missing.id) }));
    void run(async () => {
      await actions.toggleMods(
        id,
        targets.map((t) => t.onDisk),
        true,
      );
      // 与批量启停同一个窗口：重扫回来之前行还按旧文件名画，这期间再操作要按盘上的新名字
      setRenamed((prev) => {
        const names = new Map(prev.base === base ? prev.names : []);
        for (const t of targets) names.set(t.listed, enabledFileName(t.onDisk));
        return { base, names };
      });
    }, ACTION_ERROR.toggleMod).then(() =>
      setDepsBusy((b) => {
        const enabling = new Set(b.enabling);
        enabling.delete(missing.id);
        return { ...b, enabling };
      }),
    );
  };

  const removeOrphans = (orphans: readonly ModRow[]) => {
    // 按钮在孤儿有启停尚未完成时带原因禁用（orphansLock），点下这一刻的改名记录就是盘上的名字；确认框开着时页面点不到别的开关
    const files = orphans.map((r) => ({ fileName: diskName(r), name: r.name }));
    void (async () => {
      const ok = await confirm({
        title: DEPS_COPY.removeOrphansTitle(orphans.length),
        tone: "danger",
        confirmLabel: MODS_COPY.removeConfirm,
        body: (
          <div className={styles.confirmBody}>
            <p>
              {DEPS_COPY.removeOrphansBody(
                orphans.map((r) => r.name),
                orphans.reduce((sum, r) => sum + r.size, 0),
              )}
            </p>
          </div>
        ),
      });
      if (!ok) return;
      setDepsBusy((b) => ({ ...b, orphans: true }));
      await run(() => actions.removeMods(id, files), ACTION_ERROR.removeMod);
      setDepsBusy((b) => ({ ...b, orphans: false }));
    })();
  };

  const depsPanel = (
    <Appear>
      {depsPanelShown && (
        <ModDepsPanel
          key="deps"
          view={depsData}
          error={depsError}
          lock={lock}
          orphansLock={orphansLock}
          busy={depsBusy}
          onEnable={enableProvider}
          onSearch={(modId) => go({ page: "discover", kind: "mod", forInstance: id, query: modId })}
          onRepair={() => void repairDeps()}
          onRemoveOrphans={removeOrphans}
          onRetry={deps.reload}
        />
      )}
    </Appear>
  );

  const dialogs = (
    <>
      {preview !== null && (
        <UpdatePreviewModal key={preview.key} open={previewOpen} queryId={queryId} rows={previewRows} lock={ops.modsReason} onClose={() => setPreviewOpen(false)} onConfirm={confirmPreview} />
      )}
      {switchTarget !== null && (
        <SwitchVersionModal
          key={switchTarget.key}
          open={switchOpen}
          inst={inst}
          row={switchTarget.row}
          lock={lock !== undefined ? lock : isUpdating(switchTarget.row) ? MODS_COPY.switchUpdating : undefined}
          onClose={() => setSwitchOpen(false)}
          onConfirm={confirmSwitch}
        />
      )}
      {relationsRow !== null && (
        <ModRelationsModal
          open={relationsOpen}
          name={relationsRow.name}
          relations={report === null ? null : modRelations(report, rows, relationsRow)}
          error={depsError}
          onClose={() => setRelationsOpen(false)}
        />
      )}
    </>
  );

  return {
    report,
    depsPanel,
    dialogs,
    remove,
    openPreview,
    openRelations,
    openSwitch,
  };
}
