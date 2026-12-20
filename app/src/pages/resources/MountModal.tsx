import { useState } from "react";
import { LOADER_NAME } from "../../copy/common";
import type { InstanceSummary } from "../../domain/adapt";
import { lastSegment } from "../../domain/paths";
import { InstanceAvatar } from "../../launch/InstanceAvatar";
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
import { GLOBAL_PACKS_COPY } from "./copy";
import styles from "./resources.module.css";

export type MountDialogMode =
  | { mode: "import"; paths: readonly string[] }
  | { mode: "promote"; item: GlobalPackItemDto; sourceInstance: string }
  | { mode: "manage"; item: GlobalPackItemDto };

function mountableInstances(instances: readonly InstanceSummary[]): InstanceSummary[] {
  return instances.filter((i) => i.status === "ready" && !i.placeholder);
}

function instanceSubline(inst: InstanceSummary): string {
  const loader = LOADER_NAME[inst.loader];
  return inst.mcVersion === null ? loader : `${inst.mcVersion} · ${loader}`;
}

export function PackMountModal({
  kind,
  dialog,
  onClose,
}: {
  kind: PackKindDto;
  dialog: MountDialogMode;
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

  const initialSelected = (): Set<string> => {
    if (dialog.mode === "manage") {
      return new Set(dialog.item.instances.map((m) => m.instance_id));
    }
    if (dialog.mode === "promote") {
      const set = new Set(dialog.item.instances.map((m) => m.instance_id));
      set.add(dialog.sourceInstance);
      return set;
    }
    return new Set();
  };

  const [checked, setChecked] = useState<Set<string>>(initialSelected);
  const [saving, setSaving] = useState(false);

  const lockedIds = new Set<string>(runningIds);
  if (dialog.mode === "promote") lockedIds.add(dialog.sourceInstance);

  const toggle = (id: string) => {
    if (lockedIds.has(id)) return;
    setChecked((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const selectAllUnlocked = () => {
    setChecked((prev) => {
      const next = new Set(prev);
      for (const inst of candidates) {
        if (!lockedIds.has(inst.id)) next.add(inst.id);
      }
      return next;
    });
  };

  const clearAllUnlocked = () => {
    setChecked((prev) => {
      const next = new Set(prev);
      for (const inst of candidates) {
        if (!lockedIds.has(inst.id)) next.delete(inst.id);
      }
      return next;
    });
  };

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

  const mountLookup =
    dialog.mode === "import" ? new Map() : new Map(dialog.item.instances.map((m) => [m.instance_id, m]));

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
          <Button loading={saving} onClick={() => void submit()}>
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
          <span className={styles.modalSectionTitle}>{copy.instancesHeading}</span>
          {candidates.length > 0 && (
            <div className={styles.modalSectionButtons}>
              <Button size="sm" variant="ghost" onClick={selectAllUnlocked}>
                {copy.selectAll}
              </Button>
              <Button size="sm" variant="ghost" onClick={clearAllUnlocked}>
                {copy.selectNone}
              </Button>
            </div>
          )}
        </div>

        {candidates.length === 0 ? (
          <p className={styles.modalHint}>{copy.noInstances}</p>
        ) : (
          <div className={styles.instanceChecklist}>
            {candidates.map((inst) => {
              const isSource = dialog.mode === "promote" && inst.id === dialog.sourceInstance;
              const isRunning = runningIds.has(inst.id);
              const mount = mountLookup.get(inst.id);
              return (
                <div key={inst.id} className={styles.instanceCheckRow}>
                  <div className={styles.instanceCheckLeft}>
                    <Checkbox
                      checked={checked.has(inst.id)}
                      disabled={isSource || isRunning}
                      ariaLabel={inst.name}
                      onChange={() => toggle(inst.id)}
                    />
                    <InstanceAvatar instance={inst} size={24} status={false} lift={false} />
                    <div className={styles.instanceCheckMeta}>
                      <span className={styles.instanceCheckName}>{inst.name}</span>
                      <span className={styles.instanceCheckSub}>
                        {inst.isolated === false ? `${instanceSubline(inst)} · ${copy.sharedWorkdirNote}` : instanceSubline(inst)}
                      </span>
                    </div>
                  </div>
                  <div className={styles.instanceCheckTags}>
                    {isSource && (
                      <Tag size="sm" tone="accent">
                        {copy.sourceBadge}
                      </Tag>
                    )}
                    {mount?.active === true && (
                      <Tag size="sm" tone="ok">
                        {copy.activeInGame}
                      </Tag>
                    )}
                    {isRunning && (
                      <Tag size="sm" tone="warn">
                        {copy.runningLocked}
                      </Tag>
                    )}
                  </div>
                </div>
              );
            })}
          </div>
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
