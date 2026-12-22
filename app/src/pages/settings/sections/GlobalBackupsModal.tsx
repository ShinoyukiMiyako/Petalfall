import { useEffect, useState } from "react";
import { ACTION_ERROR } from "../../../copy/flows";
import { formatBytes } from "../../../domain/format";
import { useLoadingGate } from "../../../lib/loading-gate";
import { useReflow } from "../../../lib/reflow";
import { useShell } from "../../../shell/shell";
import { useRunner } from "../../../shell/useRunner";
import { errorText } from "../../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../../state/launcher";
import {
  deleteSourceWorldBackup,
  exportWorldBackupArchive,
  useAllWorldBackups,
  type SourceWorldBackupsDto as World,
  type WorldBackupDto as Backup,
} from "../../../state/queries/global-backups";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Loadable } from "../../../ui/Loadable";
import { Modal } from "../../../ui/Modal";
import { Select } from "../../../ui/Select";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { WORLD_BACKUP_COPY as worldCopy } from "../../instance/copy";
import { RECOVER_WORLD_COPY as recover } from "../../instance/recover-copy";
import { backupMoment } from "../../instance/WorldBackupsModal";
import { GLOBAL_BACKUPS_COPY as c, LOAD_COPY } from "../copy";
import { useLoadedSettings } from "../SettingsGate";
import s from "../settings.module.css";

/** 「恢复到实例」下拉里「来源实例」一项的值：实例 id 是文件夹名，不会为空。 */
const SOURCE_INSTANCE = "";

export function GlobalBackupsModal({ open, onClose }: { open: boolean; onClose: () => void }) {
  const settings = useLoadedSettings();
  const list = useAllWorldBackups(settings.gameDir, open);
  const { refresh } = list;
  useEffect(() => {
    if (open) refresh();
  }, [open, refresh]);
  const gate = useLoadingGate(open && list.status === "loading");
  const stack = useReflow<HTMLDivElement>();
  const { confirm, saveFile } = useShell();
  const actions = useLauncherActions();
  const run = useRunner();
  const instances = useLauncherSelector((st) => st.instances);
  const available = instances.filter((i) => i.status !== "installing" && !i.placeholder);
  const [picked, setPicked] = useState<string | null>(null);
  const chosen = available.find((i) => i.id === picked);
  /** 明确选了实例就都恢复到它；否则恢复到存档自己的来源实例，来源是共用存档或实例已不可用时没有目标。来源 id 取自备份文件夹名，大小写可能与实例不同。 */
  const targetOf = ({ source }: World) => chosen ?? (source.scope === "instance" ? available.find((i) => i.id.toLowerCase() === source.id.toLowerCase()) : undefined);
  const noTargetReason = available.length === 0 ? c.noTarget : c.noSource;
  const [busy, setBusy] = useState(false);

  const exportZip = async (w: World, b: Backup) => {
    setBusy(true);
    await run(async () => {
      const dialog = { title: worldCopy.exportDialogTitle(b.level_name ?? w.world), filter: { name: worldCopy.exportFilter, extensions: ["zip"] } };
      const destination = await saveFile(dialog, b.file);
      if (destination === null) return;
      const result = await exportWorldBackupArchive(w.source, w.world, b.file, destination);
      actions.toast("success", c.exported, result.path);
    }, ACTION_ERROR.exportWorld);
    setBusy(false);
  };

  const restore = async (w: World, b: Backup) => {
    const target = targetOf(w);
    if (target === undefined) return;
    const name = b.level_name ?? w.world;
    const ok = await confirm({ ...recover.confirm(name, backupMoment(b.created_at), target.name), tone: "primary" });
    if (!ok) return;
    setBusy(true);
    const outcome = await run(() => actions.recoverWorld(target.id, w.source, w.world, name, b.file), ACTION_ERROR.restoreWorld);
    setBusy(false);
    if (outcome.ok) onClose();
  };

  const remove = async (w: World, b: Backup) => {
    const body = c.removeBody(b.level_name ?? w.world, backupMoment(b.created_at));
    if (!(await confirm({ title: c.removeTitle, body, confirmLabel: c.remove, tone: "danger" }))) return;
    setBusy(true);
    await run(() => deleteSourceWorldBackup(w.source, w.world, b.file), ACTION_ERROR.deleteWorldBackup);
    setBusy(false);
  };

  const body = () => {
    if (list.status === "error") {
      return (
        <Callout tone="danger" announce action={<Button size="sm" onClick={list.reload}>{LOAD_COPY.retry}</Button>}>
          <span className={s.calloutTitle}>{recover.loadError}</span>
          <span className={s.errorText}>{errorText(list.error)}</span>
        </Callout>
      );
    }
    if (list.status !== "ready") return null;
    const { worlds, unreadable } = list.data;
    return (
      <div ref={stack} className={s.cardBody}>
        {unreadable.length > 0 && <Callout tone="warn">{recover.unreadable(unreadable.length)}</Callout>}
        {worlds.length === 0 ? (
          // 有备份清单无法解析时不能说「暂无备份」，只留上面那条提示
          unreadable.length === 0 && <p className={s.mutedText}>{c.empty}</p>
        ) : available.length === 0 ? (
          <Callout tone="info">{c.noTarget}</Callout>
        ) : (
          <div className={s.backupLine}>
            <span className={s.subheading}>{c.target}</span>
            <Select
              size="sm"
              className={s.selectWide}
              ariaLabel={c.target}
              value={chosen?.id ?? SOURCE_INSTANCE}
              onChange={(id) => setPicked(id === SOURCE_INSTANCE ? null : id)}
              disabled={busy}
              options={[{ value: SOURCE_INSTANCE, label: c.targetSource }, ...available.map((i) => ({ value: i.id, label: i.name }))]}
            />
          </div>
        )}
        {worlds.map((w) => (
          <section key={JSON.stringify([w.source, w.world])} className={s.backupGroup}>
            <div className={s.backupLine}>
              <strong className={s.subheading}>{w.world}</strong>
              {w.source.scope === "shared" ? (
                <Tag>{recover.sourceShared}</Tag>
              ) : (
                <>
                  <span className={s.mutedText}>{recover.sourceInstance(w.source.id)}</span>
                  {!w.source_exists && <Tag tone="warn">{c.deleted}</Tag>}
                </>
              )}
            </div>
            {w.backups.map((b) => (
              <div key={b.file} className={s.backupLine}>
                <div className={s.subsectionText}>
                  {b.level_name !== null && b.level_name !== w.world && <span>{b.level_name}</span>}
                  <span title={b.file}>{backupMoment(b.created_at)}</span>
                  <div className={s.inlineActions}>
                    <Tag size="sm">{worldCopy.kindLabel[b.kind]}</Tag>
                    <span className={s.mutedText}>{formatBytes(b.size_bytes)}</span>
                  </div>
                </div>
                <div className={s.inlineActions}>
                  <Button size="sm" disabled={busy} onClick={() => void exportZip(w, b)}>{c.export}</Button>
                  <Button size="sm" disabled={busy} disabledReason={targetOf(w) === undefined ? noTargetReason : undefined} onClick={() => void restore(w, b)}>
                    {c.restore}
                  </Button>
                  <Button size="sm" variant="ghost" disabled={busy} onClick={() => void remove(w, b)}>{c.remove}</Button>
                </div>
              </div>
            ))}
          </section>
        ))}
      </div>
    );
  };

  return (
    <Modal open={open} onClose={onClose} title={c.title} size="lg" dismissible={!busy}>
      <Loadable view={gate.view} skeleton={<Skeleton shape="text" lines={5} />}>{body}</Loadable>
    </Modal>
  );
}
