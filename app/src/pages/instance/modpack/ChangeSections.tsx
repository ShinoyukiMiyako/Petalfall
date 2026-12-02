// 整合包的变更清单：差异摘要（将要做的）与更新记录（已经做的）共用一份画法。
// 空的分区不画；每个分区先列 8 项，多出的点「显示全部 N 项」展开，展开的部分淡入淡出。
// Mod 名、文件名与路径都是第三方文字，一律经 ThirdPartyText 过滤；Mod 行不画版本箭头：计划与记录都不给 Mod 的版本。
// 放进弹窗时把弹窗与它包在同一个 LayoutGroup 里：分区展开收起时换外形，经布局组带着弹窗面板与下方的分区沿同一条弹簧形变，
// 弹窗这一层不必知道哪个分区展开着。分区铺着与弹窗同色的底，下方分区滑开时像幕布一样揭开正在淡入的部分。

import { motion, type Transition } from "framer-motion";
import { useState, type ReactElement } from "react";
import { springs } from "../../../lib/motion";
import type { HistoryModDto, ModpackHistoryEntryDto, ModpackPlanDto, PlanModDto } from "../../../state/queries/modpack";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { LabelSlot } from "../../../ui/LabelSlot";
import { Tag } from "../../../ui/Tag";
import { ThirdPartyText } from "../../shared/ThirdPartyText";
import styles from "./ChangeSections.module.css";
import { MODPACK_CHANGES_COPY } from "./copy";

/** 一处变更清单的内容：Mod 的增改删、整合包自带文件与脚本的计数、几类文件清单。 */
export interface ChangeSet {
  added: readonly (PlanModDto | HistoryModDto)[];
  updated: readonly (PlanModDto | HistoryModDto)[];
  removed: readonly (PlanModDto | HistoryModDto)[];
  bundled: readonly string[];
  scripts: number;
  replaced: readonly string[];
  kept: readonly string[];
  withheld: readonly string[];
  reenabled: readonly string[];
  unlinked: readonly string[];
}

/** 计划里的变更；只有处理中断时才有未处理的文件，计划里没有。 */
export function planChanges(plan: ModpackPlanDto): ChangeSet {
  return {
    added: plan.added,
    updated: plan.updated,
    removed: plan.removed,
    bundled: plan.bundled_changed,
    scripts: plan.scripts_changed,
    replaced: plan.player_replaced,
    kept: plan.soft_kept,
    withheld: plan.not_placed,
    reenabled: plan.disabled_maybe_reenabled,
    unlinked: [],
  };
}

/** 一条更新记录里的变更；被换回整合包版本的文件即移进备份的那些。 */
export function recordChanges(record: ModpackHistoryEntryDto): ChangeSet {
  return {
    added: record.added,
    updated: record.updated,
    removed: record.removed,
    bundled: record.bundled_changed,
    scripts: record.scripts_changed,
    replaced: record.player_backed_up,
    kept: record.soft_kept,
    withheld: record.not_placed,
    reenabled: record.disabled_maybe_reenabled,
    unlinked: record.unlinked,
  };
}

/** 每个分区先列出的条数，多出的折起来。 */
export const CHANGES_FOLD_AT = 8;

type ModChange = PlanModDto | HistoryModDto;

type ModKey = "added" | "updated" | "removed";
type FileKey = "replaced" | "kept" | "withheld" | "reenabled" | "unlinked";

type Section =
  | { key: ModKey; kind: "mods"; title: string; items: readonly ModChange[] }
  | { key: "bundled" | "scripts"; kind: "count"; text: string }
  | { key: FileKey; kind: "files"; title: string; note: string; items: readonly string[] };

type SectionKey = Section["key"];

/** 按固定顺序列出不空的分区：Mod 的增改删，两行计数，再是几类文件。 */
function sectionsOf(changes: ChangeSet, tense: "plan" | "done"): Section[] {
  const copy = MODPACK_CHANGES_COPY;
  const out: Section[] = [];
  const mods = (key: ModKey, title: string) => {
    if (changes[key].length > 0) out.push({ key, kind: "mods", title, items: changes[key] });
  };
  const files = (key: FileKey, title: string, note: string) => {
    if (changes[key].length > 0) out.push({ key, kind: "files", title, note, items: changes[key] });
  };
  mods("added", copy.added);
  mods("updated", copy.updated);
  mods("removed", copy.removed);
  if (changes.bundled.length > 0) out.push({ key: "bundled", kind: "count", text: copy.packFiles(changes.bundled.length) });
  if (changes.scripts > 0) out.push({ key: "scripts", kind: "count", text: copy.scripts(changes.scripts) });
  files("replaced", copy.replaced, tense === "plan" ? copy.replacedNote : copy.replacedDoneNote);
  files("kept", copy.kept, copy.keptNote);
  files("withheld", copy.withheld, copy.withheldNote);
  files("reenabled", copy.reenabled, copy.reenabledNote);
  files("unlinked", copy.unlinked, copy.unlinkedNote);
  return out;
}

/** 分区的位移与弹窗面板的形变走同一条弹簧。 */
const MORPH: Transition = { layout: springs.morph };

export function ChangeSections({ changes, tense }: { changes: ChangeSet; tense: "plan" | "done" }): ReactElement {
  const sections = sectionsOf(changes, tense);
  const [expanded, setExpanded] = useState<ReadonlySet<SectionKey>>(new Set());
  // 清单的外形：有哪些分区、哪几个展开着。只有它变了分区才量布局
  const signature = sections.map((s) => (expanded.has(s.key) ? `${s.key}+` : s.key)).join("|");
  const toggle = (key: SectionKey) =>
    setExpanded((prev) => {
      const next = new Set(prev);
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  return (
    <div className={styles.sections}>
      {sections.map((section) => (
        <motion.section key={section.key} className={styles.section} data-section={section.key} layout="position" layoutDependency={signature} transition={MORPH}>
          {section.kind === "count" ? (
            <p className={styles.count}>{section.text}</p>
          ) : (
            <>
              <h3 className={styles.title}>{section.title}</h3>
              {section.kind === "files" && <p className={styles.note}>{section.note}</p>}
              <FoldedList items={section.items} unfolded={expanded.has(section.key)} onToggle={() => toggle(section.key)} />
            </>
          )}
        </motion.section>
      ))}
    </div>
  );
}

/** 文件行是一条路径，Mod 行是一个 Mod。 */
function itemRow(item: ModChange | string): ReactElement {
  if (typeof item !== "string") return <ModRow key={item.path} mod={item} />;
  return (
    <li key={item} className={styles.row}>
      <ThirdPartyText text={item} field="path" />
    </li>
  );
}

function FoldedList({ items, unfolded, onToggle }: { items: readonly (ModChange | string)[]; unfolded: boolean; onToggle(): void }) {
  const rest = items.slice(CHANGES_FOLD_AT);
  const label = unfolded ? MODPACK_CHANGES_COPY.showLess : MODPACK_CHANGES_COPY.showAll(items.length);
  return (
    <>
      <ul className={styles.list}>{items.slice(0, CHANGES_FOLD_AT).map(itemRow)}</ul>
      <Appear>
        {unfolded && rest.length > 0 && (
          <ul key="rest" className={styles.list}>
            {rest.map(itemRow)}
          </ul>
        )}
      </Appear>
      {rest.length > 0 && (
        <span className={styles.toggle}>
          <Button variant="ghost" size="sm" aria-expanded={unfolded} aria-label={label} iconRight="chevron-down" iconRightFlipped={unfolded} onClick={onToggle}>
            <LabelSlot current={label} options={[MODPACK_CHANGES_COPY.showAll(items.length), MODPACK_CHANGES_COPY.showLess]} />
          </Button>
        </span>
      )}
    </>
  );
}

/** 没有标题的 Mod 用文件名；更新记录只记路径，文件名取路径的最后一段。 */
function modFileName(mod: ModChange): string {
  if ("file_name" in mod) return mod.file_name;
  return mod.path.slice(mod.path.lastIndexOf("/") + 1);
}

function ModRow({ mod }: { mod: ModChange }) {
  return (
    <li className={styles.row}>
      {mod.title !== null ? <ThirdPartyText text={mod.title} field="mod_title" /> : <ThirdPartyText text={modFileName(mod)} field="file_name" />}
      {mod.provenance === "bundled" && (
        <Tag size="sm" tone="neutral">
          {MODPACK_CHANGES_COPY.fromPack}
        </Tag>
      )}
    </li>
  );
}
