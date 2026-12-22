import { useState } from "react";
import { LOADER_NAME } from "../../copy/common";
import type { InstanceSummary } from "../../domain/adapt";
import { lastSegment } from "../../domain/paths";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import {
  importSharedPacks,
  promotePackToShared,
  removeGlobalPack,
  setSharedPackInstances,
  type GlobalPackItemDto,
  type PackKindDto,
} from "../../state/queries/resource-hub";
import { activeSession } from "../../state/selectors";
import { Button } from "../../ui/Button";
import { Checkbox } from "../../ui/Checkbox";
import { List, ListRow } from "../../ui/ListRow";
import { Modal } from "../../ui/Modal";
import { Tag } from "../../ui/Tag";
import { InstanceCheckRow } from "../shared/InstanceCheckRow";
import { GLOBAL_PACKS_COPY } from "./copy";
import { applySelection, folderGroupOf, initialFirst, lockWithGroup, mountableInstances, type FolderGroups } from "./mount-selection";
import styles from "./resources.module.css";

export type MountDialogMode =
  | { mode: "import"; paths: readonly string[] }
  | { mode: "promote"; item: GlobalPackItemDto; sourceInstance: string }
  | { mode: "manage"; item: GlobalPackItemDto };

function instanceSubline(inst: InstanceSummary): string {
  const loader = LOADER_NAME[inst.loader];
  return inst.mcVersion === null ? loader : `${inst.mcVersion} · ${loader}`;
}

export function PackMountModal({
  kind,
  dialog,
  sharedFolders,
  onClose,
}: {
  kind: PackKindDto;
  dialog: MountDialogMode;
  sharedFolders: FolderGroups;
  onClose: () => void;
}) {
  const copy = GLOBAL_PACKS_COPY.importModal;
  const noun = kind === "resource_pack" ? GLOBAL_PACKS_COPY.resourcePack.noun : GLOBAL_PACKS_COPY.shader.noun;
  const instances = useLauncherSelector((s) => s.instances);
  const runningIds = useLauncherSelector((s) => {
    const set = new Set<string>();
    for (const inst of s.instances) {
      if (activeSession(s, inst.id) !== null || inst.activity === "running" || inst.activity === "launching") {
        set.add(inst.id);
      }
    }
    return set;
  });
  const actions = useLauncherActions();
  const run = useRunner();

  const candidates = mountableInstances(instances);
  const mounts = dialog.mode === "import" ? [] : dialog.item.instances;

  const [initial] = useState((): ReadonlySet<string> => {
    const ids = mounts.map((m) => m.instance_id);
    if (dialog.mode === "promote") ids.push(dialog.sourceInstance);
    return applySelection(new Set(ids), ids, true, sharedFolders, candidates);
  });
  const [checked, setChecked] = useState(initial);
  const [saving, setSaving] = useState(false);
  const rows = initialFirst(candidates, initial, dialog.mode === "promote" ? dialog.sourceInstance : null);
  const checkedRows = rows.filter((inst) => checked.has(inst.id)).length;
  // 导入与加入共享池不改勾选也有事可做：文件要先进共享池
  const unchanged = dialog.mode === "manage" && checked.size === initial.size && [...checked].every((id) => initial.has(id));

  const lockedSelf = new Set<string>(runningIds);
  if (dialog.mode === "promote") lockedSelf.add(dialog.sourceInstance);
  const lockedIds = lockWithGroup(lockedSelf, sharedFolders);
  const runningLocked = lockWithGroup(runningIds, sharedFolders);

  const setSelected = (ids: readonly string[], on: boolean) => {
    const targets = ids.filter((id) => !lockedIds.has(id));
    setChecked((prev) => applySelection(prev, targets, on, sharedFolders, candidates));
  };
  const setAll = (on: boolean) => setSelected(candidates.map((i) => i.id), on);

  const submit = async () => {
    setSaving(true);
    const chosen = [...checked];
    if (dialog.mode === "import") {
      const res = await run(() => importSharedPacks(kind, dialog.paths, chosen), copy.importFailed);
      setSaving(false);
      if (!res.ok) return;
      actions.toast("success", copy.importedToast(dialog.paths.length));
      onClose();
      return;
    }
    if (dialog.mode === "promote") {
      const res = await run(
        () => promotePackToShared(kind, dialog.sourceInstance, dialog.item.file_name, chosen),
        copy.promoteFailed,
      );
      setSaving(false);
      if (!res.ok) return;
      actions.toast("success", copy.promotedToast(dialog.item.file_name));
      onClose();
      return;
    }
    const poolName = dialog.item.pool_file_name ?? dialog.item.file_name;
    const res = await run(() => setSharedPackInstances(kind, poolName, chosen), copy.manageFailed);
    setSaving(false);
    if (!res.ok) return;
    actions.toast("success", copy.managedToast(dialog.item.file_name));
    onClose();
  };

  const title =
    dialog.mode === "import"
      ? copy.importTitle(noun, dialog.paths.length)
      : dialog.mode === "promote"
        ? copy.promoteTitle(dialog.item.file_name)
        : copy.manageTitle(dialog.item.file_name);

  const hint =
    dialog.mode === "import"
      ? copy.importHint
      : dialog.mode === "promote"
        ? copy.promoteHint(dialog.sourceInstance)
        : copy.manageHint;

  const confirmLabel =
    dialog.mode === "import" ? copy.confirmImport : dialog.mode === "promote" ? copy.confirmPromote : copy.confirmManage;

  const mountLookup = new Map(mounts.map((m) => [m.instance_id, m]));

  const sharedSubline = (inst: InstanceSummary, group: readonly string[]): string => {
    const running = group.find((id) => runningIds.has(id));
    const note =
      running !== undefined && !runningIds.has(inst.id)
        ? copy.sharedFolderRunning(noun, running)
        : copy.sharedFolderNote(noun);
    return `${instanceSubline(inst)} · ${note}`;
  };

  return (
    <Modal
      open
      size="md"
      closeOnScrim={false}
      title={title}
      icon={kind === "resource_pack" ? "resource-pack" : "shader"}
      onClose={onClose}
      footer={
        <div className={styles.modalFooter}>
          <Button variant="ghost" disabled={saving} onClick={onClose}>
            {copy.cancel}
          </Button>
          <Button variant="primary" loading={saving} disabledReason={unchanged ? copy.unchangedReason : undefined} onClick={() => void submit()}>
            {confirmLabel}
          </Button>
        </div>
      }
    >
      <div className={styles.modalBody}>
        <p className={styles.modalHint}>{hint}</p>

        {dialog.mode === "import" && dialog.paths.length > 0 && (
          <List>
            {dialog.paths.map((p) => (
              <ListRow key={p} size="sm" title={lastSegment(p)} />
            ))}
          </List>
        )}

        <div className={styles.modalSectionHead}>
          <div className={styles.modalSectionLabel}>
            <span className={styles.modalSectionTitle}>{copy.instancesHeading}</span>
            {candidates.length > 0 && <span className={styles.modalSectionCount}>{copy.selectedCount(checkedRows, candidates.length)}</span>}
          </div>
          {candidates.length > 0 && (
            <div className={styles.modalSectionButtons}>
              <Button size="sm" variant="ghost" onClick={() => setAll(true)}>
                {copy.selectAll}
              </Button>
              <Button size="sm" variant="ghost" onClick={() => setAll(false)}>
                {copy.selectNone}
              </Button>
            </div>
          )}
        </div>

        {candidates.length === 0 ? (
          <p className={styles.modalHint}>{copy.noInstances}</p>
        ) : (
          <List>
            {rows.map((inst) => {
              const isSource = dialog.mode === "promote" && inst.id === dialog.sourceInstance;
              const isActive = mountLookup.get(inst.id)?.active === true;
              const isRunning = runningIds.has(inst.id);
              const group = folderGroupOf(inst.id, sharedFolders);
              return (
                <InstanceCheckRow
                  key={inst.id}
                  inst={inst}
                  meta={group === null ? instanceSubline(inst) : <span className={styles.sharedNote}>{sharedSubline(inst, group)}</span>}
                  checked={checked.has(inst.id)}
                  onToggle={(on) => setSelected([inst.id], on)}
                  ariaLabel={inst.name}
                  locked={lockedIds.has(inst.id)}
                  inactive={runningLocked.has(inst.id)}
                  trailing={
                    isSource || isActive || isRunning ? (
                      <>
                        {isSource && (
                          <Tag size="sm" tone="accent">
                            {copy.sourceBadge}
                          </Tag>
                        )}
                        {isActive && (
                          <Tag size="sm" tone="ok">
                            {copy.activeInGame}
                          </Tag>
                        )}
                        {isRunning && (
                          <Tag size="sm" tone="warn">
                            {copy.runningLocked}
                          </Tag>
                        )}
                      </>
                    ) : undefined
                  }
                />
              );
            })}
          </List>
        )}
      </div>
    </Modal>
  );
}

export function PackRemoveModal({
  kind,
  item,
  onClose,
}: {
  kind: PackKindDto;
  item: GlobalPackItemDto;
  onClose: () => void;
}) {
  const copy = GLOBAL_PACKS_COPY.removeModal;
  const actions = useLauncherActions();
  const run = useRunner();

  const hasInstances = item.instances.length > 0;
  const hasPool = item.in_pool && item.pool_file_name !== null;
  const bothExist = hasInstances && hasPool;

  const [removeInstances, setRemoveInstances] = useState(hasInstances);
  const [removePool, setRemovePool] = useState(!hasInstances && hasPool);
  const [removing, setRemoving] = useState(false);

  const canConfirm = (hasInstances && removeInstances) || (hasPool && removePool);

  const submit = async () => {
    if (!canConfirm) return;
    setRemoving(true);
    const targets = removeInstances
      ? item.instances.map((m) => ({ instance_id: m.instance_id, file_name: m.file_name }))
      : [];
    const res = await run(
      () => removeGlobalPack(kind, item.pool_file_name, targets, hasPool && removePool),
      copy.removeFailed,
    );
    setRemoving(false);
    if (!res.ok) return;
    actions.toast("success", copy.removedToast(item.file_name));
    onClose();
  };

  return (
    <Modal
      open
      size="sm"
      closeOnScrim={false}
      title={copy.title(item.file_name)}
      icon="trash"
      onClose={onClose}
      footer={
        <div className={styles.modalFooter}>
          <Button variant="ghost" disabled={removing} onClick={onClose}>
            {copy.cancel}
          </Button>
          <Button variant="danger" loading={removing} disabled={!canConfirm} onClick={() => void submit()}>
            {copy.confirm}
          </Button>
        </div>
      }
    >
      <div className={styles.modalBody}>
        {bothExist ? (
          <>
            <p className={styles.modalHint}>{copy.lead}</p>
            <Checkbox
              checked={removeInstances}
              label={copy.fromInstances(item.instances.length)}
              onChange={setRemoveInstances}
            />
            <Checkbox checked={removePool} label={copy.fromPool} onChange={setRemovePool} />
          </>
        ) : hasPool ? (
          <p className={styles.modalHint}>{copy.onlyPoolLead}</p>
        ) : (
          <p className={styles.modalHint}>{copy.onlyInstanceLead(item.instances.length)}</p>
        )}
      </div>
    </Modal>
  );
}
