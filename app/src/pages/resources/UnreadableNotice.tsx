// 资源库列表上方的提示：设置读不出、没有列进来的实例。三个页签共用。

import { failureReasonText } from "../../copy/backend-reasons";
import type { UnreadableInstanceDto } from "../../state/queries/resource-hub";
import { Appear } from "../../ui/Appear";
import { Callout } from "../../ui/Callout";
import { RESOURCES_PAGE_COPY } from "./copy";
import styles from "./resources.module.css";

export function UnreadableNotice({ unreadable }: { unreadable: readonly UnreadableInstanceDto[] }) {
  // 共用游戏目录的几个实例因同一个文件读不出时，原因是同一句，只写一次
  const reasons = [...new Set(unreadable.map((u) => failureReasonText(u.reason)))];
  return (
    <Appear>
      {unreadable.length > 0 && (
        <Callout key="unreadable" tone="warn" fullText>
          <div className={styles.errorBody}>
            <span className={styles.errorTitle}>{RESOURCES_PAGE_COPY.unreadable(unreadable.map((u) => u.instance_id))}</span>
            {reasons.map((reason) => (
              <span key={reason} className={styles.errorDetail}>
                {reason}
              </span>
            ))}
          </div>
        </Callout>
      )}
    </Appear>
  );
}
