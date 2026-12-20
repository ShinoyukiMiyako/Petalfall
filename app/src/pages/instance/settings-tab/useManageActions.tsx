import { AnimatePresence } from "framer-motion";
import { useState } from "react";
import type { InstanceSummary } from "../../../domain/adapt";
import { errorText } from "../../../state/errors";
import { useLauncherSelector } from "../../../state/launcher";
import { useUpgradeRecord } from "../../../state/queries/clone-upgrade";
import { useGameSettingsBackup } from "../../../state/queries/game-settings";
import { sharedWorkingDirGame } from "../../../state/selectors";
import { brokenBlockReason, upgradeEntryReason, type InstanceOps } from "../ops";
import { RestoreSettingsDialog } from "../RestoreSettingsDialog";
import { RevertUpgradeDialog } from "../RevertUpgradeDialog";
import { SHARE_SETTINGS_COPY } from "../share-settings-copy";
import { ShareSettingsModal } from "../ShareSettingsModal";
import { UpgradeInstanceModal } from "../UpgradeInstanceModal";

type Dialog = "share" | "restore" | "upgrade" | "revert";

/** 头图与设置页共用同一组查询、禁用原因和弹窗。升级入口还要检查外置加载器，回滚不受这条限制。 */
export function useManageActions(inst: InstanceSummary, ops: InstanceOps) {
  const [dialog, setDialog] = useState<Dialog | null>(null);
  const close = () => setDialog(null);
  const action = (name: Dialog, disabledReason: string | undefined) => ({
    disabled: disabledReason !== undefined,
    disabledReason,
    onSelect: () => setDialog(name),
  });
  // 有升级记录才给「回滚升级」；占位项的目录还没落盘，不问。记录读不出来时菜单项照样在、禁用并说明原因
  const upgradeRecord = useUpgradeRecord(inst.placeholder ? null : inst.id);
  const record = upgradeRecord.status === "ready" ? upgradeRecord.data : null;
  // 应用游戏设置留下了备份才给「恢复应用前的游戏设置」；占位项与损坏的实例定不下工作目录，不问。读不出来时同样禁用并说明原因
  const settingsBackup = useGameSettingsBackup(inst.placeholder || inst.status === "broken" ? null : inst.id);
  const backup = settingsBackup.status === "ready" ? settingsBackup.data : null;
  const sharedGame = useLauncherSelector((s) => sharedWorkingDirGame(s, inst));
  const shareReason = inst.placeholder
    ? SHARE_SETTINGS_COPY.placeholder
    : inst.status === "broken"
      ? brokenBlockReason(inst, SHARE_SETTINGS_COPY.broken)
      : ops.settingsReason;
  // 恢复要写回设置文件：开着的游戏（或共用这份设置的不隔离实例开着的游戏）退出时会按内存里的状态重写，写回的留不住
  const restoreReason =
    ops.settingsReason !== undefined
      ? ops.settingsReason
      : ops.busy
        ? SHARE_SETTINGS_COPY.restoreRunning
        : sharedGame !== null
          ? SHARE_SETTINGS_COPY.restoreSharedRunning(sharedGame)
          : undefined;

  return {
    share: action("share", shareReason),
    restore: settingsBackup.status === "error"
      ? action("restore", errorText(settingsBackup.error))
      : backup === null ? null : action("restore", restoreReason),
    upgrade: action("upgrade", upgradeEntryReason(inst, ops.upgradeReason)),
    revert: upgradeRecord.status === "error"
      ? action("revert", errorText(upgradeRecord.error))
      : record === null ? null : action("revert", ops.upgradeReason),
    dialogs: (
      <AnimatePresence>
        {dialog === "share" && <ShareSettingsModal key="share" inst={inst} lockReason={shareReason} onClose={close} />}
        {dialog === "restore" && backup !== null && (
          <RestoreSettingsDialog key="restore" inst={inst} backup={backup} lockReason={restoreReason} onClose={close} />
        )}
        {dialog === "upgrade" && <UpgradeInstanceModal key="upgrade" inst={inst} lockReason={ops.upgradeReason} onClose={close} />}
        {dialog === "revert" && record !== null && (
          <RevertUpgradeDialog key="revert" inst={inst} record={record} lockReason={ops.upgradeReason} onClose={close} />
        )}
      </AnimatePresence>
    ),
  };
}
