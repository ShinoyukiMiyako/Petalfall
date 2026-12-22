// 弹窗里勾选一批实例时的一行：复选框、实例头像、名称与说明，勾上后整行铺选中底色。放在 List 里用。
// 复选框是唯一的交互控件；这一行为什么不能改，由调用方写进说明位或尾部标签。

import type { ReactNode } from "react";
import type { InstanceSummary } from "../../domain/adapt";
import { InstanceAvatar } from "../../launch/InstanceAvatar";
import { Checkbox } from "../../ui/Checkbox";
import { ListRow } from "../../ui/ListRow";
import styles from "./InstanceCheckRow.module.css";

export interface InstanceCheckRowProps {
  inst: InstanceSummary;
  meta: ReactNode;
  checked: boolean;
  onToggle(on: boolean): void;
  /** 复选框的可访问名称。 */
  ariaLabel: string;
  /** 勾选不能改。 */
  locked: boolean;
  /** 此刻不可用，整行淡化。锁定不一定淡化：必选的行照常显示。 */
  inactive: boolean;
  trailing?: ReactNode;
}

export function InstanceCheckRow({ inst, meta, checked, onToggle, ariaLabel, locked, inactive, trailing }: InstanceCheckRowProps) {
  return (
    <ListRow
      title={<span className={styles.name}>{inst.name}</span>}
      meta={
        <span className={styles.meta} title={typeof meta === "string" ? meta : undefined}>
          {meta}
        </span>
      }
      leading={
        <span className={styles.lead}>
          <Checkbox checked={checked} onChange={onToggle} disabled={locked} ariaLabel={ariaLabel} />
          <InstanceAvatar instance={inst} size={32} />
        </span>
      }
      trailing={trailing}
      selected={checked}
      inactive={inactive}
    />
  );
}
