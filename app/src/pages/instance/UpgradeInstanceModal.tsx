// 升级游戏版本：选目标 -> 预检（逐个 Mod 的结论）-> 选择每个 Mod 的去留与是否在副本上升级 -> 入队。头图菜单经
// AnimatePresence 只在打开时挂载它。

import type { JSX } from "react";
import type { InstanceSummary } from "../../domain/adapt";

export interface UpgradeInstanceModalProps {
  inst: InstanceSummary;
  /** 实例此刻不能升级的原因（与菜单项同一条）；能升级为 undefined。 */
  lockReason: string | undefined;
  onClose: () => void;
}

export function UpgradeInstanceModal(props: UpgradeInstanceModalProps): JSX.Element {
  void props;
  throw new Error("地基占位：升级弹窗");
}
