// 恢复应用游戏设置之前的 options.txt 与服务器列表的确认框。头图菜单在实例有应用前留下的备份时经 AnimatePresence 只在
// 打开时挂载它。与回滚升级同一种危险确认：应用之后在游戏里改过的设置会丢。实例此刻不能恢复时原因写进正文，确认键不可按。

import type { JSX } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import type { SettingsBackupDto } from "../../state/queries/game-settings";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import { WarnNote } from "../../ui/WarnNote";
import styles from "./delete.module.css";
import { SHARE_SETTINGS_COPY as COPY } from "./share-settings-copy";
import { backupMoment } from "./WorldBackupsModal";

export interface RestoreSettingsDialogProps {
  inst: InstanceSummary;
  backup: SettingsBackupDto;
  /** 实例此刻不能恢复的原因；能恢复为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

export function RestoreSettingsDialog({ inst, backup, lockReason, onClose }: RestoreSettingsDialogProps): JSX.Element {
  const run = useRunner();
  const actions = useLauncherActions();

  // 框在确认时已经关上，结果只经通知报告：失败由外层统一错误处理弹出
  const restore = async () => {
    const outcome = await run(() => actions.restoreGameSettings([inst.id]), COPY.restoreError);
    if (outcome.ok) actions.toast("success", COPY.restored(inst.name));
  };

  return (
    <ConfirmDialog
      open
      title={COPY.restoreTitle(inst.name)}
      tone="danger"
      confirmLabel={COPY.restoreConfirm}
      confirmDisabled={lockReason !== undefined}
      onConfirm={() => void restore()}
      onClose={onClose}
      body={
        <div className={styles.body}>
          <p>{COPY.restoreBody(backupMoment(backup.applied_at), backup.source)}</p>
          {inst.isolated === false && <p>{COPY.restoreShared}</p>}
          {lockReason !== undefined && <WarnNote>{lockReason}</WarnNote>}
        </div>
      }
    />
  );
}
