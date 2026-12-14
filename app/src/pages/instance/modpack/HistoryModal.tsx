// 整合包的更新记录：新的在前，每条一行（种类、来回两版、相对时刻），点开看这次改了什么。
// 自托管签名整合包的更新还留着服主为那一版写的更新说明，排在详情最前面。
// 只在开着时订阅记录与整合包状态：关着的弹窗不为每个整合包实例多读一次记录。关上后退场画的是关上那一刻的样子。
// 展开收起与记录晚到时弹窗面板沿形变弹簧变尺寸：弹窗、记录行与变更清单的分区放在同一个布局组里，哪一块换了外形，
// 组里的节点一起量布局、一起动；展开的详情淡入淡出，下面的行像幕布一样滑开、滑回。
// 底栏的「回到上一版」只在有可回的上一版时出现（与整合包卡同一口径），「改用整合包的配置」只在有更新时保留下来、此刻
// 仍可改用的配置时出现，都排在左侧：它们晚到时「关闭」不挪位置。

import { LayoutGroup, motion, type Transition } from "framer-motion";
import { useState } from "react";
import { Icon } from "../../../art/Icon";
import { formatRelativeLabel } from "../../../domain/format";
import { UpdateNotes } from "../../../launch/UpdateNotes";
import { springs } from "../../../lib/motion";
import { useNow } from "../../../state/launcher";
import { useModpackAdoptable, useModpackHistory, useModpackSyncStatus, type ModpackHistoryEntryDto } from "../../../state/queries/modpack";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { EmptyState } from "../../../ui/EmptyState";
import { Loadable } from "../../../ui/Loadable";
import { Modal } from "../../../ui/Modal";
import { Skeleton } from "../../../ui/Skeleton";
import { Tag } from "../../../ui/Tag";
import { loadableView, ModuleError, useModuleView } from "../parts";
import { ChangeSections, recordChanges } from "./ChangeSections";
import { MODPACK_HISTORY_COPY } from "./copy";
import styles from "./history.module.css";
import { historyEntryText, historyKind, historyLoaderText, recordHasDetails } from "./history-model";
import type { HistoryModalProps } from "./types";

const COPY = MODPACK_HISTORY_COPY;

/** 记录行的位移与弹窗面板的形变走同一条弹簧。 */
const MORPH: Transition = { layout: springs.morph };

export function HistoryModal({ open, queryId, rollbackLock, onClose, onRollback, onAdopt }: HistoryModalProps) {
  const id = open ? queryId : null;
  const history = useModpackHistory(id);
  const status = useModpackSyncStatus(id);
  const adoptable = useModpackAdoptable(id);
  // 加载门放在渲染 Modal 的这一层：骨架换成记录时这一层重渲染，面板才接得住尺寸变化
  const view = useModuleView(history);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(new Set());
  // 每次打开都从全部收起开始
  if (!open && expanded.size > 0) setExpanded(new Set());
  const entries = view.view === "ready" && history.status === "ready" ? history.data : null;
  // 弹窗的外形：加载、出错还是记录，以及哪几条展开着。只有它变了才量布局
  const signature = `${view.view}|${entries === null ? "" : entries.map((e) => (expanded.has(e.id) ? `${e.id}+` : e.id)).join(",")}`;
  const canRollback = status.status === "ready" && status.data.rollback_target !== null;
  // 读不出可改用的配置时只是不给这个入口：记录本身照常看
  const canAdopt = adoptable.status === "ready" && adoptable.data.length > 0;

  const toggle = (entryId: string) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(entryId)) next.delete(entryId);
      else next.add(entryId);
      return next;
    });

  return (
    <LayoutGroup inherit={false}>
      <Modal
        open={open}
        onClose={onClose}
        size="md"
        title={COPY.title}
        layoutKey={signature}
        footerStart={
          canRollback || canAdopt ? (
            <>
              {canRollback && (
                <Button variant="ghost" icon="rollback" disabledReason={rollbackLock} onClick={onRollback}>
                  {COPY.rollback}
                </Button>
              )}
              {canAdopt && (
                <Button variant="ghost" icon="switch" disabledReason={rollbackLock} onClick={onAdopt}>
                  {COPY.adopt}
                </Button>
              )}
            </>
          ) : undefined
        }
        footer={<Button onClick={onClose}>{COPY.close}</Button>}
      >
        <Loadable view={loadableView(view.view)} skeleton={<HistorySkeleton />}>
          {() => {
            if (history.status === "error") return <ModuleError title={COPY.loadFailed} error={history.error} onRetry={history.reload} />;
            if (entries === null) throw new Error("更新记录的加载门已放行，记录却还在读取");
            return (
              <Appear>
                {entries.length === 0 ? (
                  <EmptyState key="empty" compact scene="clock" title={COPY.empty} />
                ) : (
                  <HistoryEntries key="entries" entries={entries} expanded={expanded} signature={signature} onToggle={toggle} />
                )}
              </Appear>
            );
          }}
        </Loadable>
      </Modal>
    </LayoutGroup>
  );
}

/** 读取中的占位：典型的 3 行，行高与记录行一致。 */
const SKELETON_ROWS = 3;

function HistorySkeleton() {
  return (
    <div className={styles.entries}>
      {Array.from({ length: SKELETON_ROWS }, (_, i) => (
        <div key={i} className={styles.head}>
          <Skeleton shape="block" width={40} height={20} radius="xs" />
          <span className={styles.text}>
            <Skeleton shape="text" width="40%" />
          </span>
          <Skeleton shape="text" width={48} />
        </div>
      ))}
    </div>
  );
}

function HistoryEntries({
  entries,
  expanded,
  signature,
  onToggle,
}: {
  entries: readonly ModpackHistoryEntryDto[];
  expanded: ReadonlySet<string>;
  signature: string;
  onToggle(entryId: string): void;
}) {
  const now = useNow(30_000);
  return (
    <ul className={styles.entries}>
      {entries.map((entry) => (
        <HistoryEntryRow key={entry.id} entry={entry} now={now} unfolded={expanded.has(entry.id)} signature={signature} onToggle={() => onToggle(entry.id)} />
      ))}
    </ul>
  );
}

function HistoryEntryRow({ entry, now, unfolded, signature, onToggle }: { entry: ModpackHistoryEntryDto; now: number; unfolded: boolean; signature: string; onToggle(): void }) {
  const text = historyEntryText(entry);
  const kind = historyKind(entry.kind);
  const loader = historyLoaderText(entry);
  const details = recordHasDetails(entry);
  const head = (
    <>
      <Tag size="sm" tone={kind.tone}>
        {kind.label}
      </Tag>
      <span className={styles.text}>{text}</span>
      <span className={styles.time}>{formatRelativeLabel(entry.at, now)}</span>
    </>
  );
  return (
    <motion.li className={styles.entry} data-entry={entry.id} layout="position" layoutDependency={signature} transition={MORPH}>
      {details ? (
        <button type="button" className={styles.head} data-toggle="" aria-expanded={unfolded} aria-label={COPY.expand(text)} onClick={onToggle}>
          {head}
          <motion.span className={styles.chevron} animate={{ rotate: unfolded ? 180 : 0 }} transition={springs.settle} initial={false}>
            <Icon name="chevron-down" size={16} />
          </motion.span>
        </button>
      ) : (
        <div className={styles.head}>
          {head}
          {/* 与可展开的行对齐：时刻停在同一列 */}
          <span className={styles.chevron} aria-hidden="true" />
        </div>
      )}
      {/* 展开时详情淡入，下面的行滑开；收起时它淡出并让出位置，下面的行滑回来盖住它 */}
      <Appear>
        {unfolded && details && (
          <div key="details" className={styles.details}>
            {entry.update_notes !== null && <UpdateNotes text={entry.update_notes} />}
            {loader !== null && <p className={styles.loader}>{loader}</p>}
            <ChangeSections changes={recordChanges(entry)} tense="done" />
          </div>
        )}
      </Appear>
    </motion.li>
  );
}
