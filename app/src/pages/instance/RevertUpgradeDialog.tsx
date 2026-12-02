// 回滚最近一次升级的确认框：写明从哪个版本回到哪个版本、回滚几个 Mod 的更新，存档不随之回滚。头图菜单在有升级记录时
// 经 AnimatePresence 只在打开时挂载它。

import type { JSX } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import type { UpgradeRecordDto } from "../../state/queries/clone-upgrade";

export interface RevertUpgradeDialogProps {
  inst: InstanceSummary;
  record: UpgradeRecordDto;
  /** 实例此刻不能回滚的原因（与升级同一条）；能回滚为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

export function RevertUpgradeDialog(props: RevertUpgradeDialogProps): JSX.Element {
  void props;
  throw new Error("地基占位：回滚确认框");
}
