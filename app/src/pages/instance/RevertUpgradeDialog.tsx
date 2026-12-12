// 回滚最近一次升级的确认框：写明从哪个版本回到哪个版本、回滚几个 Mod 的更新，存档不随之回滚。头图菜单在有升级记录时
// 经 AnimatePresence 只在打开时挂载它。
// 与删除实例、结束游戏同一种危险确认（初始聚焦「取消」，回车不会直接回滚）；确认即关框，回滚做完再发通知，与删除实例确认后的顺序一致。
// 确认框的确认键不挂悬停原因：实例此刻被锁（打开期间游戏启动了、别的任务占住了）时原因写进正文，确认键不可按。

import type { JSX } from "react";
import { ACTION_ERROR, TASK_TOAST } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import type { UpgradeRecordDto } from "../../state/queries/clone-upgrade";
import { ConfirmDialog } from "../../ui/ConfirmDialog";
import { WarnNote } from "../../ui/WarnNote";
import styles from "./delete.module.css";
import { recordedVersion, REVERT_COPY } from "./revert-copy";

export interface RevertUpgradeDialogProps {
  inst: InstanceSummary;
  record: UpgradeRecordDto;
  /** 实例此刻不能回滚的原因（与升级同一条）；能回滚为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

export function RevertUpgradeDialog({ inst, record, lockReason, onClose }: RevertUpgradeDialogProps): JSX.Element {
  const run = useRunner();
  const actions = useLauncherActions();
  const c = REVERT_COPY;
  const from = recordedVersion(record.from);
  const to = recordedVersion(record.to);
  // 升级中途进程被杀时记录停在安装或迁移阶段：当前装着的未必是目标，只说升级未完成、回到升级前
  const versions = record.stage === "done" ? c.restore(from, to) : c.unfinished(from, to);
  const changes = [versions];
  if (record.migrated > 0) changes.push(c.modsRolledBack(record.migrated));
  if (record.disabled > 0) changes.push(c.modsReenabled(record.disabled));

  // 框在确认时已经关上，结果只经通知报告：失败由外层统一错误处理弹出，成功说明存档未随之回滚
  const revert = async () => {
    const outcome = await run(() => actions.revertUpgrade(inst.id), ACTION_ERROR.revertUpgrade);
    if (!outcome.ok) return;
    const toast = TASK_TOAST.reverted(inst.name);
    actions.toast("success", toast.title, toast.body);
  };

  return (
    <ConfirmDialog
      open
      title={c.title(inst.name)}
      tone="danger"
      confirmLabel={c.confirm}
      confirmDisabled={lockReason !== undefined}
      onConfirm={() => void revert()}
      onClose={onClose}
      body={
        <div className={styles.body}>
          <p>{c.paragraph(changes)}</p>
          <p>{c.worldsKept}</p>
          {/* 就地升级前备份过的存档：回滚不碰存档，要回到升级前的存档只能从这些备份里恢复 */}
          {record.world_backups.length > 0 && (
            <>
              <p>{c.backupsLead}</p>
              <ul className={styles.list}>
                {record.world_backups.map((b) => (
                  <li key={b.world}>{b.world}</li>
                ))}
              </ul>
              <p>{c.backupsHint}</p>
            </>
          )}
          {lockReason !== undefined && <WarnNote>{lockReason}</WarnNote>}
        </div>
      }
    />
  );
}
