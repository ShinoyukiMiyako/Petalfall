// Mod 页的依赖检查卡与单个 Mod 的依赖关系弹窗。只吃 props 与回调：读体检、调动作都在 Mod 页里，
// 这里不订阅状态，面板换内容时表格不跟着重渲染。

import { motion, type Transition } from "framer-motion";
import { useLayoutEffect } from "react";
import { useLoadingGate } from "../../lib/loading-gate";
import { springs } from "../../lib/motion";
import { cx } from "../../lib/util";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { CardHeader } from "../../ui/CardHeader";
import { Loadable } from "../../ui/Loadable";
import { Modal } from "../../ui/Modal";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { DEPS_COPY } from "./copy";
import styles from "./deps.module.css";
import type { DepsView, MissingView, ModRelations, RelationEntry, RepairSummary } from "./deps-model";
import type { ModRow } from "./model";

/** 面板上进行中的动作，各占一格：一个动作结束只清自己那一格，不让仍在进行的另一个按钮恢复可点。 */
export interface DepsBusy {
  orphans: boolean;
  /** 正在启用提供方的缺前置 id。 */
  enabling: ReadonlySet<string>;
}

export const DEPS_IDLE: DepsBusy = { orphans: false, enabling: new Set() };

export interface ModDepsPanelProps {
  /** 体检读到时的内容；读取失败时为 null，改画 error。 */
  view: DepsView | null;
  /** 读取失败的原因（给玩家看的一句）。 */
  error: string | null;
  /** 改动 Mod 文件被挡住的原因（游戏运行、安装、移动中），启用与安装带它禁用；可用为 undefined。 */
  lock: string | undefined;
  /** 「移除这些前置」被挡住的原因：lock，或孤儿里有启停尚未完成的文件（盘上是哪个名字未知）；可用为 undefined。 */
  orphansLock: string | undefined;
  busy: DepsBusy;
  onEnable(missing: MissingView): void;
  onSearch(id: string): void;
  onRepair(): void;
  onRemoveOrphans(orphans: readonly ModRow[]): void;
  onRetry(): void;
}

export function ModDepsPanel({ view, error, lock, orphansLock, busy, onEnable, onSearch, onRepair, onRemoveOrphans, onRetry }: ModDepsPanelProps) {
  if (view === null) {
    if (error === null) throw new Error("依赖检查卡要么有体检结果，要么有读取失败的原因");
    return (
      <Card padding="lg">
        <CardHeader
          level={2}
          icon="alert"
          title={DEPS_COPY.errorTitle}
          actions={
            <Button variant="ghost" size="sm" onClick={onRetry}>
              {DEPS_COPY.retry}
            </Button>
          }
        />
        <p className={styles.error}>{error}</p>
      </Card>
    );
  }
  return (
    <Card padding="lg">
      <CardHeader level={2} icon="link" title={DEPS_COPY.title} />
      <div className={styles.groups}>
        {view.missing.length > 0 && (
          <section className={styles.group}>
            <div className={styles.groupHead}>
              <h3 className={styles.groupTitle}>{DEPS_COPY.missingTitle(view.missing.length)}</h3>
              {view.repairable && (
                <Button size="sm" icon="download" disabledReason={lock} onClick={onRepair}>
                  {DEPS_COPY.repair}
                </Button>
              )}
            </div>
            <ul className={styles.list}>
              {view.missing.map((m) => (
                <li key={m.id} className={styles.item}>
                  <span className={styles.itemText}>
                    {m.disabledProviders.length > 0
                      ? DEPS_COPY.disabledRow(
                          m.id,
                          m.requiredBy,
                          m.disabledProviders.map((r) => r.name),
                        )
                      : DEPS_COPY.missingRow(m.id, m.requiredBy)}
                  </span>
                  {m.enable !== null ? (
                    <Button
                      size="sm"
                      className={styles.itemAction}
                      aria-label={DEPS_COPY.enableLabel(m.enable.name)}
                      disabledReason={lock}
                      loading={busy.enabling.has(m.id)}
                      onClick={() => onEnable(m)}
                    >
                      {DEPS_COPY.enable}
                    </Button>
                  ) : (
                    <Button size="sm" variant="ghost" icon="search" className={styles.itemAction} onClick={() => onSearch(m.id)}>
                      {DEPS_COPY.search(m.id)}
                    </Button>
                  )}
                </li>
              ))}
            </ul>
          </section>
        )}
        {view.versions.length > 0 && (
          <section className={styles.group}>
            <h3 className={styles.groupTitle}>{DEPS_COPY.versionTitle(view.versions.length)}</h3>
            <ul className={styles.list}>
              {view.versions.map((v) => (
                <li key={v.key} className={styles.item}>
                  <span className={styles.itemText}>{DEPS_COPY.versionRow(v.requiredBy, v.id, v.constraint, v.found)}</span>
                </li>
              ))}
            </ul>
          </section>
        )}
        {view.duplicates.length > 0 && (
          <section className={styles.group}>
            <h3 className={styles.groupTitle}>{DEPS_COPY.duplicateTitle(view.duplicates.length)}</h3>
            <ul className={styles.list}>
              {view.duplicates.map((d) => (
                <li key={d.id} className={styles.item}>
                  <span className={styles.itemText}>{DEPS_COPY.duplicateRow(d.id, d.files)}</span>
                </li>
              ))}
            </ul>
          </section>
        )}
        {view.orphans.length > 0 && (
          <section className={styles.group}>
            <div className={styles.groupHead}>
              <h3 className={styles.groupTitle}>{DEPS_COPY.orphansTitle(view.orphans.length)}</h3>
              <Button size="sm" variant="danger" icon="trash" disabledReason={orphansLock} loading={busy.orphans} onClick={() => onRemoveOrphans(view.orphans)}>
                {DEPS_COPY.removeOrphans}
              </Button>
            </div>
            <p className={styles.note}>{DEPS_COPY.orphansBody}</p>
            <p className={styles.note}>{DEPS_COPY.names(view.orphans.map((r) => r.name))}</p>
          </section>
        )}
      </div>
    </Card>
  );
}

export interface ModRelationsModalProps {
  open: boolean;
  /** 这个 Mod 的显示名。 */
  name: string;
  /** 体检还没读到（或还没包含这个文件）时为 null，先占骨架。 */
  relations: ModRelations | null;
  /** 体检读取失败的原因；没有失败为 null。 */
  error: string | null;
  onClose(): void;
}

/** 单个 Mod 的依赖关系：左栏它的前置（缺的标未安装），右栏以它为前置的 Mod。停用的文件标出来，它们此刻不参与加载。 */
export function ModRelationsModal({ open, name, relations, error, onClose }: ModRelationsModalProps) {
  const layoutKey = error !== null ? "error" : relations === null ? "loading" : `${relations.requires.length}/${relations.missing.length}/${relations.requiredBy.length}`;
  return (
    <Modal open={open} onClose={onClose} title={DEPS_COPY.relationsTitle(name)} icon="link" layoutKey={layoutKey}>
      {error !== null ? (
        <p className={styles.error}>{DEPS_COPY.checkFailed(error)}</p>
      ) : (
        <div className={styles.relations}>
          <section className={styles.column}>
            <h3 className={styles.columnTitle}>{DEPS_COPY.requiresLabel}</h3>
            {relations === null ? (
              <RelationSkeleton />
            ) : relations.requires.length === 0 && relations.missing.length === 0 ? (
              <p className={styles.empty}>{DEPS_COPY.noRequires}</p>
            ) : (
              <ul className={styles.list}>
                {relations.requires.map((e) => (
                  <RelationItem key={e.fileName} entry={e} />
                ))}
                {relations.missing.map((id) => (
                  <li key={`missing:${id}`} className={styles.entry}>
                    <span className={cx(styles.entryName, styles.missing)}>{DEPS_COPY.notInstalled(id)}</span>
                  </li>
                ))}
              </ul>
            )}
          </section>
          <section className={styles.column}>
            <h3 className={styles.columnTitle}>{DEPS_COPY.requiredByLabel}</h3>
            {relations === null ? (
              <RelationSkeleton />
            ) : relations.requiredBy.length === 0 ? (
              <p className={styles.empty}>{DEPS_COPY.noRequiredBy}</p>
            ) : (
              <ul className={styles.list}>
                {relations.requiredBy.map((e) => (
                  <RelationItem key={e.fileName} entry={e} />
                ))}
              </ul>
            )}
          </section>
        </div>
      )}
    </Modal>
  );
}

function RelationItem({ entry }: { entry: RelationEntry }) {
  return (
    <li className={styles.entry}>
      <span className={styles.entryName}>{entry.name}</span>
      {!entry.enabled && <Tag size="sm">{DEPS_COPY.disabledTag}</Tag>}
    </li>
  );
}

function RelationSkeleton() {
  return (
    <div className={styles.list}>
      <Skeleton shape="text" width="70%" />
      <Skeleton shape="text" width="50%" />
    </div>
  );
}

/** 补装确认框正文换外形时与弹窗面板同一条弹簧。 */
const MORPH: Transition = { layout: springs.morph };

/** 补装确认框正文此刻能说什么。empty（全部无法自动安装）与 failed 时没有可安装的，确认键换成另一条出路或一直不可按，见 useDependencyRepair。 */
export type RepairConfirmState =
  | { kind: "loading" }
  | { kind: "ready"; summary: RepairSummary }
  | { kind: "empty"; unresolved: readonly string[] }
  | { kind: "failed"; reason: string };

export interface RepairConfirmBodyProps {
  state: RepairConfirmState;
  /** 正文换上结果的那一刻调用（加载门给出内容时，骨架出现过的已停够），确认框的按钮跟着这一刻换。 */
  onSettled?: () => void;
}

/**
 * 补装确认框的正文。计划到达前后是同一个组件：确认框原地换内容时它不重挂，加载门接着算，
 * 等待期内就到了的不闪骨架，骨架出现过的停够最短时长再交叉淡化成内容。
 */
export function RepairConfirmBody({ state, onSettled }: RepairConfirmBodyProps) {
  const gate = useLoadingGate(state.kind === "loading");
  const shape = gate.view === "content" ? state.kind : "loading";
  const settled = gate.view === "content";
  // 布局副作用里换按钮：与正文换内容落在同一帧、同一次布局测量里，确认框与按钮一起形变一趟
  useLayoutEffect(() => {
    if (settled) onSettled?.();
  }, [settled, onSettled]);
  return (
    <motion.div layout="position" layoutDependency={shape} transition={MORPH}>
      <Loadable view={gate.view} busyLabel={DEPS_COPY.repairLoading} skeleton={<RepairSkeleton />}>
        {() => <RepairSettled state={state} />}
      </Loadable>
    </motion.div>
  );
}

function RepairSkeleton() {
  return (
    <div className={styles.confirmBody}>
      <Skeleton shape="text" lines={2} />
    </div>
  );
}

function RepairSettled({ state }: { state: RepairConfirmState }) {
  if (state.kind === "loading") throw new Error("加载门给出内容时补装计划一定已经到了");
  if (state.kind === "failed") {
    return (
      <div className={styles.confirmBody}>
        <p>{DEPS_COPY.repairPlanFailed(state.reason)}</p>
      </div>
    );
  }
  if (state.kind === "empty") {
    return (
      <div className={styles.confirmBody}>
        <p>{DEPS_COPY.repairNothing}</p>
        {state.unresolved.length > 0 && <p>{DEPS_COPY.names(state.unresolved)}</p>}
      </div>
    );
  }
  const { summary } = state;
  return (
    <div className={styles.confirmBody}>
      <p>{DEPS_COPY.repairBody(summary.targets, summary.downloadBytes)}</p>
      <p>{DEPS_COPY.names(summary.prerequisites)}</p>
      {summary.unresolved.length > 0 && <p>{DEPS_COPY.repairUnresolved(summary.unresolved)}</p>}
    </div>
  );
}
