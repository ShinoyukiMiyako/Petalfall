// 第三方文字的显示部件：整合包作者写的名称、版本号、文件名、路径都经它显示，过滤规则在 domain/third-party-text。
// 普通文字单行省略，悬停或聚焦时气泡里给过滤后的全文。冒充性字样已隐去时后跟「作者写的名称」（说明、更新日志跟「作者写的说明」），提到系统命令时后跟警告图标，
// 含登录地址或登录代码时整段换成「已隐藏可疑内容」，各自带一句说明。
// 不提供复制按钮：「复制这段再按 Win+R 粘贴」正是要防的骗局。只要纯文字的地方（任务标题、aria-label）用 thirdPartyPlain。

import { useMemo } from "react";
import { Icon } from "../../art/Icon";
import { THIRD_PARTY_COPY } from "../../copy/third-party";
import { filterThirdParty, type ThirdPartyField } from "../../domain/third-party-text";
import { cx } from "../../lib/util";
import { Tag } from "../../ui/Tag";
import { Tooltip } from "../../ui/Tooltip";
import styles from "./ThirdPartyText.module.css";

export interface ThirdPartyTextProps {
  /** 第三方给出的原文。 */
  text: string;
  field: ThirdPartyField;
  className?: string;
}

export function ThirdPartyText({ text, field, className }: ThirdPartyTextProps) {
  const shown = useMemo(() => filterThirdParty(text, field), [text, field]);
  if (shown.kind === "hidden") {
    return (
      <span className={cx(styles.root, className)} data-third-party="hidden">
        <Tooltip content={THIRD_PARTY_COPY.hiddenWhy} wrap>
          <span className={cx(styles.text, styles.hidden)} tabIndex={0}>
            {THIRD_PARTY_COPY.hidden}
          </span>
        </Tooltip>
      </span>
    );
  }
  const authored =
    field === "description"
      ? { label: THIRD_PARTY_COPY.authoredDescription, why: THIRD_PARTY_COPY.authoredDescriptionWhy }
      : { label: THIRD_PARTY_COPY.authored, why: THIRD_PARTY_COPY.authoredWhy };
  return (
    <span className={cx(styles.root, className)} data-third-party="text">
      <Tooltip content={shown.text} wrap>
        <span className={styles.text} tabIndex={0}>
          {shown.text}
        </span>
      </Tooltip>
      {shown.authored && (
        <Tooltip content={authored.why} wrap>
          <span className={styles.mark} tabIndex={0}>
            <Tag size="sm" tone="warn">
              {authored.label}
            </Tag>
          </span>
        </Tooltip>
      )}
      {shown.commandHint && (
        <Tooltip content={THIRD_PARTY_COPY.commandWhy} wrap>
          <span className={cx(styles.mark, styles.command)} tabIndex={0} role="img" aria-label={THIRD_PARTY_COPY.commandWhy}>
            <Icon name="alert" size={14} />
          </span>
        </Tooltip>
      )}
    </span>
  );
}
