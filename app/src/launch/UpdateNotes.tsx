// 服主为一版整合包写的更新说明：整合包卡、启动前的确认卡、更新记录与首次订阅的确认页共用。
// 文字走第三方文字过滤的多行写法：换行保留，含登录地址或登录代码时整段换成「已隐藏可疑内容」，冒充字样逐字隐去，
// 提到系统命令时加警告标记。链接不做成可点，也没有复制按钮：更新说明正是借设备码与命令行骗人的顺手载体。
// 长文先收起到几行，放不下时才给「展开全文」。外层是布局节点：放在弹窗的布局组里时，展开收起带着弹窗面板一起形变；
// 放在卡片里时下方兄弟的位移由卡片的让位接住。

import { motion, type Transition } from "framer-motion";
import { useLayoutEffect, useMemo, useRef, useState } from "react";
import { Icon } from "../art/Icon";
import { SIGNED_SYNC_NOTICE_COPY } from "../copy/pack-gate";
import { THIRD_PARTY_COPY } from "../copy/third-party";
import { filterThirdParty } from "../domain/third-party-text";
import { springs } from "../lib/motion";
import { Button } from "../ui/Button";
import { Inset } from "../ui/Inset";
import { LabelSlot } from "../ui/LabelSlot";
import { Tag } from "../ui/Tag";
import { Tooltip } from "../ui/Tooltip";
import styles from "./UpdateNotes.module.css";

const MORPH: Transition = { layout: springs.morph };

const TOGGLE_LABELS: readonly string[] = [SIGNED_SYNC_NOTICE_COPY.notesExpand, SIGNED_SYNC_NOTICE_COPY.notesCollapse];

export interface UpdateNotesProps {
  /** 后端已过滤过一遍的原文。 */
  text: string;
}

export function UpdateNotes({ text }: UpdateNotesProps) {
  const shown = useMemo(() => filterThirdParty(text, "notes"), [text]);
  const bodyRef = useRef<HTMLParagraphElement>(null);
  const [expanded, setExpanded] = useState(false);
  // 收起时量一次放不放得下：放得下就不给展开键。展开以后一直留着键，好收回去
  const [overflowing, setOverflowing] = useState(false);
  useLayoutEffect(() => {
    const el = bodyRef.current;
    if (el === null || expanded) return;
    const measure = () => setOverflowing(el.scrollHeight > el.clientHeight + 1);
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(el);
    return () => observer.disconnect();
  }, [expanded, shown]);

  const toggleLabel = expanded ? SIGNED_SYNC_NOTICE_COPY.notesCollapse : SIGNED_SYNC_NOTICE_COPY.notesExpand;
  return (
    <motion.section className={styles.notes} data-update-notes="" layout="position" layoutDependency={expanded} transition={MORPH}>
      <div className={styles.head}>
        <h4 className={styles.title}>{SIGNED_SYNC_NOTICE_COPY.notesTitle}</h4>
        {shown.kind === "text" && shown.authored && (
          <Tooltip content={THIRD_PARTY_COPY.authoredDescriptionWhy} wrap>
            <span className={styles.mark} tabIndex={0}>
              <Tag size="sm" tone="warn">
                {THIRD_PARTY_COPY.authoredDescription}
              </Tag>
            </span>
          </Tooltip>
        )}
        {shown.kind === "text" && shown.commandHint && (
          <Tooltip content={THIRD_PARTY_COPY.commandWhy} wrap>
            <span className={styles.command} tabIndex={0} role="img" aria-label={THIRD_PARTY_COPY.commandWhy}>
              <Icon name="alert" size={14} />
            </span>
          </Tooltip>
        )}
      </div>
      <Inset>
        {shown.kind === "hidden" ? (
          <p className={styles.hidden} data-third-party="hidden">
            <span className={styles.hiddenText}>{THIRD_PARTY_COPY.hidden}</span>
            <span>{THIRD_PARTY_COPY.hiddenWhy}</span>
          </p>
        ) : (
          <p ref={bodyRef} className={styles.body} data-clamped={!expanded || undefined}>
            {shown.text}
          </p>
        )}
      </Inset>
      {overflowing && (
        <span className={styles.toggle}>
          <Button
            variant="ghost"
            size="sm"
            iconRight="chevron-down"
            iconRightFlipped={expanded}
            aria-expanded={expanded}
            onClick={() => setExpanded((prev) => !prev)}
            data-notes-toggle=""
          >
            <LabelSlot current={toggleLabel} options={TOGGLE_LABELS} />
          </Button>
        </span>
      )}
    </motion.section>
  );
}
