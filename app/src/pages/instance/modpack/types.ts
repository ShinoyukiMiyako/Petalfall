// 整合包区块里卡片与三个弹窗的属性：区块持有选中的目标版本与各弹窗的开关，卡片与弹窗只经这些属性往来。

import type { InstanceSummary } from "../../../domain/adapt";
import type { ModpackVersionDto } from "../../../state/queries/modpack";
import type { InstanceOps } from "../ops";

/** 只给 inst.modpack?.platform === "modrinth" 的实例画。 */
export interface ModpackCardProps {
  inst: InstanceSummary;
  queryId: string | null;
  ops: InstanceOps;
  /** 在版本下拉里选定版本并点了「更新到…」「换到…」。来自带校验片段的订阅链接时附带 expectedPackHash。 */
  onPlan(target: ModpackVersionDto, expectedPackHash?: string | null): void;
  onOpenHistory(): void;
  /** 「回到上一版」；未完成时的「回到中断前的版本」直接入队 finish_modpack_update，不经它。 */
  onRollback(): void;
}

export interface PlanModalProps {
  open: boolean;
  inst: InstanceSummary;
  queryId: string | null;
  /** 打开时要看的目标版本；关着时保留上一次的值供退场画完。 */
  target: { versionId: string; versionNumber: string; expectedPackHash?: string | null } | null;
  /** ops.modpackUpdateReason。 */
  lock: string | undefined;
  onClose(): void;
}

export interface HistoryModalProps {
  open: boolean;
  inst: InstanceSummary;
  queryId: string | null;
  /** 「回到上一版」此刻不能点的原因；能点为 undefined。 */
  rollbackLock: string | undefined;
  onClose(): void;
  onRollback(): void;
}

export interface RollbackModalProps {
  open: boolean;
  inst: InstanceSummary;
  queryId: string | null;
  lock: string | undefined;
  onClose(): void;
}
