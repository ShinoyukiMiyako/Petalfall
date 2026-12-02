// 复制实例：填新实例名 -> 预检 -> 确认后入队复制任务。头图菜单经 AnimatePresence 只在打开时挂载它。

import type { JSX } from "react";
import type { InstanceSummary } from "../../domain/adapt";

export interface CloneInstanceModalProps {
  inst: InstanceSummary;
  /** 实例此刻不能复制的原因（与菜单项同一条）；能复制为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

export function CloneInstanceModal(props: CloneInstanceModalProps): JSX.Element {
  void props;
  throw new Error("地基占位：复制弹窗");
}
