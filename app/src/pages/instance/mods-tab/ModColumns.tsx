import { memo, useLayoutEffect, useState, type ReactElement, type RefCallback } from "react";
import { hueOf } from "../../../art/illustrations/seed";
import { formatDate } from "../../../domain/format";
import { activeLanguage } from "../../../lib/i18n";
import { observeReflow } from "../../../lib/reflow";
import type { UpdateHold } from "../../../state/queries/instance";
import { Appear } from "../../../ui/Appear";
import { Button } from "../../../ui/Button";
import { Checkbox } from "../../../ui/Checkbox";
import { IconButton } from "../../../ui/IconButton";
import type { MenuEntry } from "../../../ui/Menu";
import { MoreMenu } from "../../../ui/MoreMenu";
import { Table, type TableColumn } from "../../../ui/Table";
import { Tag } from "../../../ui/Tag";
import { Thumb } from "../../../ui/Thumb";
import { Toggle } from "../../../ui/Toggle";
import { Tooltip } from "../../../ui/Tooltip";
import { DEPS_COPY, MODS_COPY, SOURCE_LABEL } from "../copy";
import styles from "../instance.module.css";
import { isNewMod, type ModRow } from "../model";

/** 行内操作。引用在页面的整个生命周期里不变（见 ModdedMods 的 rowActions）。 */
export interface RowActions {
  toggle(r: ModRow): void;
  update(r: ModRow): void;
  remove(r: ModRow): void;
  setHold(r: ModRow, hold: UpdateHold | null): void;
  /** 打开这一行的依赖关系弹窗。 */
  relations(r: ModRow): void;
  /** 到发现页打开这个工程的详情。 */
  details(r: ModRow): void;
  /** 打开更换版本的弹窗。 */
  switchVersion(r: ModRow): void;
  /** 勾选或取消勾选这一行。 */
  select(fileName: string): void;
}

interface ColumnDeps {
  compact: boolean;
  lock: string | undefined;
  /** 更新检查设置的锁：安装、补全、改名、删除进行中才有。 */
  holdLock: string | undefined;
  now: number;
  isUpdating(r: ModRow): boolean;
  isToggling(r: ModRow): boolean;
  actions: RowActions;
  /** 第二行登记让位的 ref（useRowReflow），引用不变。 */
  bindSub: RefCallback<HTMLSpanElement>;
}

/**
 * 表格只在属性变了时重渲染：页面为重读、让位开关这类与行无关的原因重渲染时，整张表连同每一行的外框都不动。
 * 属性里的列定义、行、选择与回调都按此保持引用（见 ModdedMods）。
 */
export const ModTable = memo(Table<ModRow>);
export const modRowKey = (r: ModRow): string => r.fileName;
export const isInactiveRow = (r: ModRow): boolean => !r.enabled;

/**
 * 第二行的让位由页面一处开关：各行把第二行登记进来，ref 的引用始终不变；开关翻转时只给登记过的挂上或摘下观察者，
 * 行不为此重渲染（以前开关经每一行的属性传下去，一次重读翻两回，每回都整表重画）。
 * 之后才挂上的行（新增的行、虚拟化后滚进来的行）登记时按此刻的开关挂。行的 ref 先于页面的 layout effect 执行，
 * 与开关同一次提交里挂上的行也由 set 一并挂好。
 */
export function useRowReflow(active: boolean): RefCallback<HTMLSpanElement> {
  const [registry] = useState(() => {
    const stops = new Map<HTMLSpanElement, (() => void) | null>();
    let on = false;
    return {
      set(next: boolean) {
        if (next === on) return;
        on = next;
        for (const [el, stop] of stops) {
          if (stop !== null) stop();
          stops.set(el, on ? observeReflow(el) : null);
        }
      },
      bind(el: HTMLSpanElement | null) {
        if (el === null) return;
        stops.set(el, on ? observeReflow(el) : null);
        return () => {
          const stop = stops.get(el);
          if (stop !== undefined && stop !== null) stop();
          stops.delete(el);
        };
      },
    };
  });
  useLayoutEffect(() => registry.set(active), [registry, active]);
  return registry.bind;
}

/** 来源标签。本地文件没能与平台上的文件对应，来源未经验证：警示色，悬停说明。 */
const SourceTag = memo(function SourceTag({ row }: { row: ModRow }) {
  if (row.platform === null)
    return (
      <Tooltip content={MODS_COPY.localUnverifiedTip} wrap>
        <Tag size="sm" tone="warn" icon="folder">
          {MODS_COPY.local}
        </Tag>
      </Tooltip>
    );
  return (
    <Tag size="sm" tone={row.platform === "modrinth" ? "ok" : "warn"} icon="globe">
      {SOURCE_LABEL[row.platform]}
    </Tag>
  );
});

/**
 * 更新状态那一格：设了更新检查（不检查更新、已锁定版本）时顶替「可更新到」，玩家先要知道这行的更新被自己管着；
 * 都没有为 null。「可更新到」带的是平台上的版本号，可能很长：版本列里压成一行、放不下就截断，悬停总能看到全文。
 * key 挂在最外层：出入场按它认出是同一个标签。
 */
function statusTag(row: ModRow): ReactElement | null {
  if (row.hold !== null) {
    return (
      <Tag key="status" size="sm">
        {row.hold.kind === "ignored" ? MODS_COPY.ignoredTag : MODS_COPY.pinnedTag}
      </Tag>
    );
  }
  if (row.update === null) return null;
  const label = MODS_COPY.updateTo(row.update.latest.version_number);
  return (
    <Tooltip key="status" content={label}>
      <Tag size="sm" tone="accent" icon="sparkle" className={styles.updateTag}>
        <span className={styles.tagText}>{label}</span>
      </Tag>
    </Tooltip>
  );
}

/**
 * 「来自整合包」：单独改过的与原样的只是提示不同，下次更新整合包时都会被换回。key 挂在最外层：出入场按它认出是同一个标签。
 */
function packTag(row: ModRow): ReactElement | null {
  if (row.pack === null) return null;
  return (
    <Tooltip key="pack" content={row.pack === "modified" ? MODS_COPY.packModifiedTip : MODS_COPY.packTip}>
      <Tag size="sm" icon="layers">
        {MODS_COPY.packTag}
      </Tag>
    </Tooltip>
  );
}

/** 紧凑档一行放不下更多标注：版本列与来源列都隐藏了，它们的标注挪进来后整行最多留这么几个。 */
const COMPACT_TAG_LIMIT = 3;

/**
 * Mod 列第二行的标注。紧凑档按来源、更新状态、来自整合包、新增、前置排，截到上限；其余档来源与更新状态各有自己的列，
 * 这里只放来自整合包、新增与前置。「来自整合包」排在新增与前置之前：删除与更新整合包时它决定这个文件的去留，截到上限时最后被挤掉。
 * 紧凑档的更新状态随更新检查晚到：来源后面常驻一个出入场的槽，标签出现时淡入、消失时淡出，同一行的其余标注由所在行的让位滑开；
 * 状态标签挤掉的那个标注也走出入场，淡出而不是同一帧消失。「来自整合包」随整合包记录晚到，同样淡入淡出：宽档为它常驻一个槽，
 * 紧凑档与其余标注走同一个槽。
 */
function modSubTags(row: ModRow, compact: boolean, now: number): ReactElement[] {
  const pack = packTag(row);
  const marks: ReactElement[] = [];
  if (isNewMod(row, now)) {
    marks.push(
      <Tag key="new" size="sm" tone="info">
        {MODS_COPY.newTag}
      </Tag>,
    );
  }
  if (row.dependencyOf !== null) {
    const label = MODS_COPY.dependencyOf(row.dependencyOf);
    marks.push(
      <Tooltip key="dependency" content={label}>
        <Tag size="sm" tone="info" icon="link" className={styles.dependencyTag}>
          <span className={styles.tagText}>{label}</span>
        </Tag>
      </Tooltip>,
    );
  }
  if (!compact)
    return [
      <Appear key="pack" itemClassName={styles.appearInline}>
        {pack}
      </Appear>,
      ...marks,
    ];
  const status = statusTag(row);
  return [
    <SourceTag key="source" row={row} />,
    <Appear key="status" itemClassName={styles.appearInline}>
      {status}
    </Appear>,
    <Appear key="marks" itemClassName={styles.appearInline}>
      {(pack === null ? marks : [pack, ...marks]).slice(0, COMPACT_TAG_LIMIT - (status === null ? 1 : 2))}
    </Appear>,
  ];
}

/**
 * Mod 列：缩略图、名称与第二行的标注。第二行登记进页面的让位开关（bindSub）：紧凑档的更新状态晚到插在来源后面时、两档的「来自整合包」晚到时，
 * 同一行的其余标注滑过去而不是跳过去。
 * 什么时候挂由页面按「第二行此刻会不会变」决定，挂上的那一趟只记位置，所以要在变化之前就挂好，不能等这一行有了更新状态再挂。
 * 本地文件一样挂：更新检查会先按哈希反查给它补上身份，同一次就为它查更新，这一行在下次重扫之前一直显示「本地文件」却带着更新状态。
 */
const ModCell = memo(function ModCell({ row, compact, now, bindSub }: { row: ModRow; compact: boolean; now: number; bindSub: RefCallback<HTMLSpanElement> }) {
  return (
    <div className={styles.modCell}>
      <Thumb url={row.iconUrl} kind="mod" hue={hueOf(row.seed)} size={40} inactive={!row.enabled} />
      <div className={styles.modText}>
        <span className={styles.modTitle}>
          <span className={styles.modName}>{row.name}</span>
          {compact && row.version !== null && <span className={styles.modVersion}>{row.version}</span>}
        </span>
        <span ref={bindSub} className={styles.modSub}>
          {row.summary !== null && <span className={styles.ellipsis}>{row.summary}</span>}
          {modSubTags(row, compact, now)}
          {!compact && row.summary === null && <span className={styles.modFile}>{row.fileName}</span>}
        </span>
      </div>
    </div>
  );
});

/** 行勾选框：只认名称与勾选状态，行里别的内容变了不重画。 */
const SelectCell = memo(function SelectCell({ fileName, name, selected, onSelect }: { fileName: string; name: string; selected: boolean; onSelect: RowActions["select"] }) {
  return <Checkbox checked={selected} onChange={() => onSelect(fileName)} ariaLabel={MODS_COPY.selectRow(name)} />;
});

const VersionCell = memo(function VersionCell({ row }: { row: ModRow }) {
  return (
    <div className={styles.versionCell}>
      {/* 真实版本号又长又没有断点（1.14.2+kotlin.2.4.21）：压成一行截断，悬停看全文。「版本未知」没有更多可看 */}
      <Tooltip content={row.version} disabled={row.version === null}>
        <span className={styles.modVersion}>{row.version === null ? MODS_COPY.versionUnknown : row.version}</span>
      </Tooltip>
      {/* 状态标签随更新检查晚到：格高按版本号一行加单行标签固定，标签出现时版本号不动；标签自己淡入淡出 */}
      <Appear itemClassName={styles.appearInline}>{statusTag(row)}</Appear>
    </div>
  );
});

const ToggleCell = memo(function ToggleCell({ row, reason, onToggle }: { row: ModRow; reason: string | undefined; onToggle: RowActions["toggle"] }) {
  return (
    <Tooltip content={MODS_COPY.toggleTip(row.enabled)} disabled={reason !== undefined}>
      <Toggle checked={row.enabled} onChange={() => onToggle(row)} ariaLabel={MODS_COPY.toggleLabel(row.name, row.enabled)} disabledReason={reason} />
    </Tooltip>
  );
});

interface ActionsCellProps {
  row: ModRow;
  compact: boolean;
  updating: boolean;
  lock: string | undefined;
  holdLock: string | undefined;
  /** 移除键的禁用原因，与开关同一条：锁住，或启停还没回来。 */
  removeReason: string | undefined;
  actions: RowActions;
}

const ActionsCell = memo(function ActionsCell({ row, compact, updating, lock, holdLock, removeReason, actions }: ActionsCellProps) {
  return (
    <div className={styles.rowActions}>
      {/* 更新按钮随更新检查晚到时淡入、更新完成后淡出；操作列右对齐，后面的两个按钮不动 */}
      <Appear itemClassName={styles.appearInline}>
        {row.update !== null &&
          (compact ? (
            <IconButton
              key="update"
              icon="download"
              label={MODS_COPY.updateLabel(row.name)}
              size="sm"
              variant="secondary"
              disabled={updating}
              focusableWhenDisabled
              disabledReason={lock}
              onClick={() => actions.update(row)}
            />
          ) : (
            <Button key="update" size="sm" disabledReason={lock} loading={updating} onClick={() => actions.update(row)} aria-label={MODS_COPY.updateLabel(row.name)}>
              {MODS_COPY.update}
            </Button>
          ))}
      </Appear>
      <MoreMenu items={rowMenu(row, { lock, holdLock, updating }, actions)} size="sm" label={MODS_COPY.more(row.name)} />
      {/* 启停还没回来时盘上是哪个名字未知：这时开确认框，确认时拿的是改名前的旧名字 */}
      <IconButton icon="trash" label={MODS_COPY.remove(row.name)} size="sm" variant="danger" disabledReason={removeReason} onClick={() => actions.remove(row)} />
    </div>
  );
});

/** 带原因禁用的菜单项属性；原因为 undefined 时可用。 */
function disabledBy(reason: string | undefined): { disabled?: true; disabledReason?: string } {
  return reason === undefined ? {} : { disabled: true, disabledReason: reason };
}

/**
 * 更多菜单里更新检查的设置。有来源且没设置时可以锁定当前版本或忽略更新；锁定过的取消锁定，忽略过的恢复检查，各撤各的。
 * 本地文件没有来源，两项都禁用并写原因。
 */
function holdMenu(r: ModRow, holdLock: string | undefined, setHold: RowActions["setHold"]): MenuEntry[] {
  const versionId = r.versionId;
  if (versionId === null) {
    const local = disabledBy(MODS_COPY.localNoUpdates);
    return [
      {
        label: MODS_COPY.lockVersion,
        ...local,
        onSelect: () => {
          throw new Error(`${r.fileName} 没有平台来源，没有可锁定的版本`);
        },
      },
      { label: MODS_COPY.ignoreUpdates, ...local, onSelect: () => setHold(r, { kind: "ignored" }) },
    ];
  }
  const lockProps = disabledBy(holdLock);
  if (r.hold === null) {
    return [
      { label: MODS_COPY.lockVersion, ...lockProps, onSelect: () => setHold(r, { kind: "pinned", version_id: versionId }) },
      { label: MODS_COPY.ignoreUpdates, ...lockProps, onSelect: () => setHold(r, { kind: "ignored" }) },
    ];
  }
  if (r.hold.kind === "pinned") return [{ label: MODS_COPY.unlockVersion, ...lockProps, onSelect: () => setHold(r, null) }];
  return [{ label: MODS_COPY.restoreUpdates, ...lockProps, onSelect: () => setHold(r, null) }];
}

interface RowMenuState {
  /** Mod 文件操作的锁（游戏运行、安装中等）。 */
  lock: string | undefined;
  /** 更新检查设置的锁。 */
  holdLock: string | undefined;
  /** 这一行正在更新：换版本要等它换完，否则后跑的那个按旧文件名只会失败。 */
  updating: boolean;
}

/**
 * 行的更多菜单：查看详情与依赖关系只读、不受锁，排在前面；更换版本改动文件，受文件操作的锁；分隔之后是更新检查的设置。
 * 本地文件认不出来源，查看详情与更换版本禁用并写原因。
 */
function rowMenu(r: ModRow, state: RowMenuState, actions: RowActions): MenuEntry[] {
  const local = r.platform === null;
  const switchReason = local ? MODS_COPY.localNoVersions : state.lock !== undefined ? state.lock : state.updating ? MODS_COPY.switchUpdating : undefined;
  return [
    { label: MODS_COPY.viewDetails, ...disabledBy(local ? MODS_COPY.localNoDetails : undefined), onSelect: () => actions.details(r) },
    { label: DEPS_COPY.relationsMenu, onSelect: () => actions.relations(r) },
    { label: MODS_COPY.switchVersion, ...disabledBy(switchReason), onSelect: () => actions.switchVersion(r) },
    { kind: "separator" },
    ...holdMenu(r, state.holdLock, actions.setHold),
  ];
}

/**
 * 随界面语言变的列宽。安装时间：「2026年12月28日」等宽 12 约 94，加单元格左右各 12，104 会把两位的月、日截掉一截；
 * 「September 28, 2026」约 130。操作（非 compact 档）：三个控件加间距与单元格左右各 12，更新按钮中文最窄 56、英文 68，
 * 再窄按钮左边会被单元格裁掉。
 */
const LANGUAGE_WIDTH = activeLanguage() === "en-US" ? { installed: 156, actions: 164 } : { installed: 120, actions: 152 };

/**
 * 列定义。每一格都是按值比对的组件，拿到的是行对象、单个状态值与引用不变的回调：表格重渲染时只有值变了的格重画。
 */
export function modColumns({ compact, lock, holdLock, now, isUpdating, isToggling, actions, bindSub }: ColumnDeps): TableColumn<ModRow>[] {
  const toggleReason = (r: ModRow): string | undefined => (lock !== undefined ? lock : isToggling(r) ? MODS_COPY.togglePending : undefined);
  return [
    {
      key: "select",
      header: (ctx) => (
        <Checkbox checked={ctx.selection === "all" ? true : ctx.selection === "some" ? "mixed" : false} onChange={() => ctx.toggleAll()} ariaLabel={MODS_COPY.selectAll} />
      ),
      width: 40,
      keepOpaque: true,
      // 勾选直接改页面持有的选择（与表格给的 toggleSelected 是同一件事）：表格每次重渲染都给一份新的 toggleSelected，接了它勾选框就每次都重画
      cell: (r, ctx) => <SelectCell fileName={r.fileName} name={r.name} selected={ctx.selected} onSelect={actions.select} />,
    },
    {
      key: "mod",
      header: MODS_COPY.colMod,
      minWidth: 260,
      sortable: true,
      cell: (r) => <ModCell row={r} compact={compact} now={now} bindSub={bindSub} />,
    },
    {
      key: "version",
      header: MODS_COPY.colVersion,
      width: 150,
      tiers: ["regular", "wide"],
      cell: (r) => <VersionCell row={r} />,
    },
    { key: "source", header: MODS_COPY.colSource, width: 120, tiers: ["regular", "wide"], sortable: true, cell: (r) => <SourceTag row={r} /> },
    {
      key: "installed",
      header: MODS_COPY.colInstalled,
      width: LANGUAGE_WIDTH.installed,
      tiers: ["regular", "wide"],
      sortable: true,
      cell: (r) => <span className={styles.modInstalled}>{formatDate(r.addedAt)}</span>,
    },
    { key: "author", header: MODS_COPY.colAuthor, width: 140, tiers: ["wide"], cell: (r) => (r.author === null ? "" : r.author) },
    {
      key: "enabled",
      header: MODS_COPY.colEnabled,
      // 排序时文字 24、间距 4、排序图标 14，加单元格左右各 12 正好 66。多留 2：非整数缩放下列宽、内边距与字宽各自取整，贴边能否放下全看取整方向
      width: 68,
      sortable: true,
      keepOpaque: true,
      // 锁住时开关自己用提示气泡写禁用原因；可用时悬停说明点了是停用还是启用。外层常驻：原因来去时开关不重挂，焦点不掉回 body
      cell: (r) => <ToggleCell row={r} reason={toggleReason(r)} onToggle={actions.toggle} />,
    },
    {
      key: "actions",
      header: MODS_COPY.colActions,
      // compact 档的更新按钮换成图标按钮，宽 30，与语言无关
      width: compact ? 128 : LANGUAGE_WIDTH.actions,
      align: "end",
      keepOpaque: true,
      cell: (r) => <ActionsCell row={r} compact={compact} updating={isUpdating(r)} lock={lock} holdLock={holdLock} removeReason={toggleReason(r)} actions={actions} />,
    },
  ];
}
