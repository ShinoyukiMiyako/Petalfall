// 搜索头图与吸顶工具条：搜索框、热门分类与展开后的全部分类、类型标签、适配实例、筛选浮层、排序。

import { AnimatePresence, motion, useReducedMotionConfig, type Variants } from "framer-motion";
import { useId, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { BlossomBranch } from "../../art/illustrations/BlossomBranch";
import { useDevicePixelRatio } from "../../art/illustrations/canvas";
import { Icon } from "../../art/Icon";
import { LOADER_NAME, PAGE_LABEL } from "../../copy/flows";
import type { InstanceSummary } from "../../domain/adapt";
import type { Platform } from "../../domain/types";
import { springs } from "../../lib/motion";
import { useReflow } from "../../lib/reflow";
import { useShell } from "../../shell/shell";
import { useManifest, type LoaderChoice } from "../../state/queries/catalog";
import type { SortField } from "../../state/queries/discover";
import type { DiscoverKind } from "../../state/route";
import { Appear } from "../../ui/Appear";
import { Badge } from "../../ui/Badge";
import { Button } from "../../ui/Button";
import { Card } from "../../ui/Card";
import { Checkbox } from "../../ui/Checkbox";
import { LabelSlot } from "../../ui/LabelSlot";
import { Popover } from "../../ui/Popover";
import { SearchInput } from "../../ui/SearchInput";
import { SegmentedControl } from "../../ui/SegmentedControl";
import { Select, type SelectOption } from "../../ui/Select";
import { Tabs } from "../../ui/Tabs";
import { Tooltip } from "../../ui/Tooltip";
import { CATEGORY_GROUP_LABEL, COMPACT_HOT_COUNT, COMPACT_TOOLBAR_TIGHT, KIND_TAB_LABEL, PLATFORM_LABEL, REGULAR_HOT_COUNT, SEARCH_COPY, SORT_LABEL } from "./copy";
import styles from "./discover.module.css";
import {
  CATEGORY_GROUPS,
  clearCategories,
  collapsedCategories,
  DISCOVER_KINDS,
  HOT_CATEGORIES,
  FILTER_LOADERS,
  loaderFilterApplies,
  onlyPlatform,
  popoverFilterCount,
  resetPopoverFilters,
  SORT_FIELDS,
  toggleCategory,
  withGameVersion,
  withLoader,
  type CategoryChip,
  type DiscoverFilters,
} from "./model";

/** 头图右侧花枝插画的尺寸，按尺寸档。头图高度各档相近，宽档再放大的话最高的花会伸出卡片上沿被裁掉。 */
const BRANCH_SIZE = { compact: { width: 150, height: 110 }, regular: { width: 210, height: 150 }, wide: { width: 210, height: 150 } } as const;

/** 收起时放几枚热门分类，按尺寸档；宽档各语言都排得下全部。 */
const HOT_COUNT = { compact: COMPACT_HOT_COUNT, regular: REGULAR_HOT_COUNT, wide: undefined } as const;

/**
 * 悬停头图时花枝轻轻上浮，离开时落回；不循环。不旋转：像素画转一个小角度就满边锯齿。
 * 上浮约 2 CSS px，按设备像素取整：125%、175% 缩放下整 2 px 是 2.5、3.5 个设备像素，停在半像素上整幅像素画会被重采样发虚。
 * 上浮与落回走 settle，与卡片悬停同一条：soft 偏慢偏软，落回时拖泥带水。
 */
export function branchSway(dpr: number): Variants {
  return {
    rest: { y: 0, transition: springs.settle },
    hover: { y: -Math.round(2 * dpr) / dpr, transition: springs.settle },
  };
}

export interface SearchHeroProps {
  filters: DiscoverFilters;
  onFilters: (next: DiscoverFilters) => void;
  /** 输入框内容变化（未防抖）。 */
  onQuery: (query: string) => void;
  /** 回车立即搜索。 */
  onSubmit: () => void;
  onImport: () => void;
  inputRef: Ref<HTMLInputElement>;
  /** 页面根用它命名。 */
  titleId: string;
}

export function SearchHero({ filters, onFilters, onQuery, onSubmit, onImport, inputRef, titleId }: SearchHeroProps) {
  const { tier } = useShell();
  const reduced = useReducedMotionConfig() === true;
  const size = BRANCH_SIZE[tier];
  const dpr = useDevicePixelRatio();
  const sway = useMemo(() => branchSway(dpr), [dpr]);
  // 展开分类时头图变高，贴底的花枝跟着滑下去，不一帧跳到新位置
  const hero = useReflow<HTMLDivElement>();
  return (
    <Card as="section" padding="lg" className={styles.heroCard}>
      <motion.div ref={hero} className={styles.hero} initial="rest" animate="rest" whileHover={reduced ? undefined : "hover"}>
        <div className={styles.heroMain}>
          {/* 标题栏已经写着页名，头图里不再占一行；读屏仍按标题找得到这一页 */}
          <h1 id={titleId} className="sk-sr-only">{PAGE_LABEL.discover}</h1>
          <span className={styles.eyebrow}>
            <Icon name="compass" size={14} />
            {SEARCH_COPY.eyebrow}
          </span>
          <div className={styles.searchRow}>
            <SearchInput
              ref={inputRef}
              size="lg"
              value={filters.query}
              onChange={onQuery}
              onEnter={onSubmit}
              placeholder={SEARCH_COPY.placeholder}
              aria-label={SEARCH_COPY.label}
              shortcut={["Ctrl", "F"]}
              className={styles.heroSearch}
            />
            <Button size="lg" variant="secondary" icon="upload" onClick={onImport}>
              {SEARCH_COPY.importButton}
            </Button>
          </div>
          {HOT_CATEGORIES[filters.kind].length > 0 && (
            <CategoryPicker filters={filters} onFilters={onFilters} hotCount={HOT_COUNT[tier]} />
          )}
        </div>
        {/* 负的上边距抵掉花枝自己的高度：头图多高只由左侧内容定，花枝贴着底，上方的留白伸进卡片内边距 */}
        <motion.div className={styles.heroArt} variants={sway} style={{ width: size.width, height: size.height, marginTop: -size.height }}>
          <BlossomBranch width={size.width} height={size.height} />
        </motion.div>
      </motion.div>
    </Card>
  );
}

/** 每一排左边的标题都按其中最宽的那条留位：收起、展开、换类型时各排胶囊的起点不动，几排的胶囊左端对齐。 */
const ROW_LABELS: readonly string[] = [SEARCH_COPY.hotCategories, ...Object.values(CATEGORY_GROUP_LABEL)];
const TOGGLE_LABELS: readonly string[] = [SEARCH_COPY.moreCategories, SEARCH_COPY.lessCategories];

interface CategoryRowView {
  id: string;
  label: string;
  chips: readonly CategoryChip[];
}

/**
 * 热门分类与「更多」：收起时是一排热门分类，后面接上选中却不在热门里的分类；展开时按组列出这种类型在 Modrinth 上的全部分类。
 * 第一排一直是同一个节点，只有一组的类型展开、收起时胶囊原地增减，由让位滑到新位置。展开键与「清除分类」接在最后一排末尾：
 * 分好几组的类型展开、收起时它们换到另一排，换的是节点，焦点由这里交给新的展开键。
 * 展开与否只在本页这一次停留里记着，离开再回来是收起的，选中的分类照常恢复、在第一排看得到。
 * hotCount 是收起时最多放几枚热门分类，不传为全部。
 */
function CategoryPicker({ filters, onFilters, hotCount }: { filters: DiscoverFilters; onFilters: (next: DiscoverFilters) => void; hotCount: number | undefined }) {
  const [expanded, setExpanded] = useState(false);
  const catalogId = useId();
  // 每次聚焦时现找在场的那个展开键，不按挂载记下：换排时旧的展开键留在 DOM 里退场；退场途中又被拉回的那一排不重挂，
  // 不会再报一次挂载，记下的还是已卸载的另一个，焦点会掉回页面开头
  const focusToggle = () => {
    const stackEl = document.getElementById(catalogId);
    if (stackEl === null) throw new Error("分类区尚未挂载");
    const toggle = [...stackEl.querySelectorAll<HTMLButtonElement>("button[aria-controls]")].find((b) => b.getAttribute("aria-controls") === catalogId && b.closest("[inert]") === null);
    if (toggle === undefined) throw new Error("分类的展开键尚未挂载");
    toggle.focus();
  };
  const refocus = useRef(false);
  useLayoutEffect(() => {
    if (!refocus.current) return;
    refocus.current = false;
    focusToggle();
  }, [expanded]);
  const rows: CategoryRowView[] = expanded
    ? CATEGORY_GROUPS[filters.kind].map((g) => ({ id: g.id, label: CATEGORY_GROUP_LABEL[g.id], chips: g.categories }))
    : [{ id: "hot", label: SEARCH_COPY.hotCategories, chips: collapsedCategories(filters.kind, filters.categories, hotCount) }];
  const [first, ...rest] = rows;
  const pick = (key: string) => {
    onFilters(toggleCategory(filters, key));
    // 点掉的是收起时接在热门后面的那枚：它随之从这一排撤下，焦点交给展开键，不掉回页面开头
    const leaves = !expanded && filters.categories.includes(key) && !collapsedCategories(filters.kind, [], hotCount).some((c) => c.key === key);
    if (leaves) focusToggle();
  };
  const tail = (
    <>
      <Button
        size="sm"
        variant="ghost"
        iconRight="chevron-down"
        iconRightFlipped={expanded}
        aria-expanded={expanded}
        aria-controls={catalogId}
        onClick={(e) => {
          refocus.current = document.activeElement === e.currentTarget;
          setExpanded(!expanded);
        }}
      >
        <LabelSlot current={expanded ? SEARCH_COPY.lessCategories : SEARCH_COPY.moreCategories} options={TOGGLE_LABELS} />
      </Button>
      <Appear itemClassName={styles.chipItem}>
        {filters.categories.length > 0 && (
          <Button
            key="clear"
            size="sm"
            variant="ghost"
            onClick={() => {
              onFilters(clearCategories(filters));
              // 「清除分类」随之撤下
              focusToggle();
            }}
          >
            {SEARCH_COPY.clearCategories}
          </Button>
        )}
      </Appear>
    </>
  );
  // 展开、收起时第一排的高度变了，下面几排跟着滑
  const stack = useReflow<HTMLDivElement>();
  return (
    <div ref={stack} id={catalogId} className={styles.categories}>
      <CategoryRow row={first} selected={filters.categories} onPick={pick}>
        {rest.length === 0 && tail}
      </CategoryRow>
      <Appear>
        {rest.map((row, i) => (
          <CategoryRow key={row.id} row={row} selected={filters.categories} onPick={pick}>
            {i === rest.length - 1 && tail}
          </CategoryRow>
        ))}
      </Appear>
    </div>
  );
}

function CategoryRow({ row, selected, onPick, children }: { row: CategoryRowView; selected: readonly string[]; onPick: (key: string) => void; children?: ReactNode }) {
  // 换资源类型、展开收起时这一排换一套：两边都有的分类从旧位置滑到新位置，新来的淡入，走掉的原地淡出
  const list = useReflow<HTMLDivElement>();
  return (
    <div className={styles.categoryRow}>
      {/* 读屏从分组的名字读到标题，这里只给眼睛看 */}
      <span className={styles.chipsLabel} aria-hidden="true">
        <LabelSlot current={row.label} options={ROW_LABELS} align="start" />
      </span>
      <div ref={list} className={styles.chips} role="group" aria-label={row.label}>
        <Appear itemClassName={styles.chipItem}>
          {row.chips.map((c) => {
            const on = selected.includes(c.key);
            // 选中态除了按钮变体还带对勾，状态不只靠颜色区分。对勾位每枚都常驻、没选中时透明：
            // 选中与取消时胶囊不变宽，同排后面的胶囊不被挤动
            return (
              <Button key={c.key} size="sm" variant={on ? "secondary" : "ghost"} icon="check" aria-pressed={on} className={styles.chip} onClick={() => onPick(c.key)}>
                {c.label}
              </Button>
            );
          })}
        </Appear>
        {children}
      </div>
    </div>
  );
}

const FIT_ANY = "__any__";

export interface ToolbarProps {
  tabsId: string;
  filters: DiscoverFilters;
  onKind: (kind: DiscoverKind) => void;
  onFit: (instanceId: string | null) => void;
  onFilters: (next: DiscoverFilters) => void;
  /** 可作为「适配实例」的实例：就绪且认得出游戏版本。 */
  fitCandidates: readonly InstanceSummary[];
}

export function Toolbar({ tabsId, filters, onKind, onFit, onFilters, fitCandidates }: ToolbarProps) {
  const [anchor, setAnchor] = useState<Element | null>(null);
  const panelId = useId();
  const count = popoverFilterCount(filters);
  const { tier } = useShell();
  const tight = tier === "compact" && COMPACT_TOOLBAR_TIGHT;
  const filterName = count > 0 ? SEARCH_COPY.filterWithCount(count) : SEARCH_COPY.filter;
  const fitOptions: SelectOption<string>[] = [
    { value: FIT_ANY, label: SEARCH_COPY.fitAny },
    ...fitCandidates.map((inst) => ({
      value: inst.id,
      label: SEARCH_COPY.fitOption(inst.name),
      hint: [inst.mcVersion, LOADER_NAME[inst.loader]].filter((s): s is string => s !== null).join(" · "),
    })),
  ];
  return (
    <div className={styles.toolbar} data-tight={tight || undefined}>
      <Tabs<DiscoverKind>
        id={tabsId}
        className={styles.kindTabs}
        variant="pill"
        size="sm"
        ariaLabel={SEARCH_COPY.kindTabs}
        value={filters.kind}
        onChange={onKind}
        items={DISCOVER_KINDS.map((k) => ({ value: k, label: KIND_TAB_LABEL[k] }))}
      />
      <div className={styles.toolbarRight}>
        {/* 适配下拉由 .fitSelect 定宽：选项来自实例列表，按最长的实例名预留的话，列表晚到或有实例装好时触发器会跟着变宽、挤动同排。
            排序下拉的选项固定，按最长的那条预留，换选中项时同排靠右的筛选按钮不被挤动 */}
        <Select<string>
          size="sm"
          ariaLabel={SEARCH_COPY.fitLabel}
          value={filters.fitInstance === null ? FIT_ANY : filters.fitInstance}
          options={fitOptions}
          onChange={(v) => onFit(v === FIT_ANY ? null : v)}
          className={styles.fitSelect}
          listMaxWidth="window"
        />
        {/* 收紧时只藏文字，按钮还是同一个节点：开着的筛选面板锚在它身上，窗口变宽变窄都不丢锚点。只剩图标时名称由提示给出 */}
        <Tooltip content={filterName} disabled={!tight}>
          <Button
            size="sm"
            variant="secondary"
            icon="filter"
            aria-haspopup="dialog"
            aria-expanded={anchor !== null}
            aria-controls={anchor !== null ? panelId : undefined}
            aria-label={filterName}
            onClick={(e) => setAnchor(anchor === null ? e.currentTarget : null)}
            className={styles.filterButton}
          >
            {!tight && SEARCH_COPY.filter}
            {/* 进页时就有的条件数不弹；之后设上第一个条件时弹出，清空时缩小淡出 */}
            <AnimatePresence initial={false}>{count > 0 && <Badge key="count" count={count} tone="accent" ring className={styles.filterBadge} />}</AnimatePresence>
          </Button>
        </Tooltip>
        <Select<SortField>
          size="sm"
          ariaLabel={SEARCH_COPY.sortLabel}
          value={filters.sort}
          options={SORT_FIELDS.map((s) => ({ value: s, label: SORT_LABEL[s] }))}
          onChange={(sort) => onFilters({ ...filters, sort })}
          className={styles.sortSelect}
          reserveWidth
        />
      </div>
      {/* 面板 portal 在文档末尾：焦点不进来的话 Tab 从筛选按钮走到排序下拉，面板一直开着，键盘到不了里面的条件 */}
      <Popover open={anchor !== null} anchor={anchor} onClose={() => setAnchor(null)} placement="bottom-end" maxWidth="window" autoFocus id={panelId} aria-label={SEARCH_COPY.filterPanel} className={styles.filterPanel}>
        <FilterPanel filters={filters} onFilters={onFilters} />
      </Popover>
    </div>
  );
}

const PLATFORM_ANY = "all" as const;
const VERSION_ANY = "__any__";
const LOADER_ANY = "any" as const;

function FilterPanel({ filters, onFilters }: { filters: DiscoverFilters; onFilters: (next: DiscoverFilters) => void }) {
  const manifest = useManifest();
  const versions =
    manifest.status === "ready"
      ? manifest.data.versions.filter((v) => v.release_type === "release" || (filters.showSnapshots && v.release_type === "snapshot")).map((v) => v.id)
      : [];
  // 当前选中的版本不在列表里（快照被隐藏、清单还没到）时仍列出它，下拉不显示成「未选择」
  const listed = filters.gameVersion !== null && !versions.includes(filters.gameVersion) ? [filters.gameVersion, ...versions] : versions;
  const only = onlyPlatform(filters.kind);
  return (
    <div className={styles.filterBody}>
      <div className={styles.filterRow}>
        <span className={styles.filterRowLabel}>{SEARCH_COPY.platformRow}</span>
        {only === null ? (
          <SegmentedControl<Platform | typeof PLATFORM_ANY>
            size="sm"
            ariaLabel={SEARCH_COPY.platformRow}
            value={filters.platform === null ? PLATFORM_ANY : filters.platform}
            onChange={(v) => onFilters({ ...filters, platform: v === PLATFORM_ANY ? null : v })}
            options={[
              { value: PLATFORM_ANY, label: SEARCH_COPY.platformAll },
              { value: "modrinth", label: PLATFORM_LABEL.modrinth },
              { value: "curseforge", label: PLATFORM_LABEL.curseforge },
            ]}
          />
        ) : (
          <span className={styles.filterFixed}>{SEARCH_COPY.platformOnly(KIND_TAB_LABEL[filters.kind], PLATFORM_LABEL[only])}</span>
        )}
      </div>
      <div className={styles.filterRow}>
        <span className={styles.filterRowLabel}>{SEARCH_COPY.gameVersionRow}</span>
        <Select<string>
          size="sm"
          block
          ariaLabel={SEARCH_COPY.gameVersionRow}
          value={filters.gameVersion === null ? VERSION_ANY : filters.gameVersion}
          options={[{ value: VERSION_ANY, label: SEARCH_COPY.gameVersionAny }, ...listed.map((id) => ({ value: id, label: id }))]}
          onChange={(v) => onFilters(withGameVersion(filters, v === VERSION_ANY ? null : v))}
        />
        <Checkbox checked={filters.showSnapshots} onChange={(showSnapshots) => onFilters({ ...filters, showSnapshots })} label={SEARCH_COPY.showSnapshots} />
      </div>
      {loaderFilterApplies(filters.kind) && (
        <div className={styles.filterRow}>
          <span className={styles.filterRowLabel}>{SEARCH_COPY.loaderRow}</span>
          <SegmentedControl<LoaderChoice | typeof LOADER_ANY>
            size="sm"
            ariaLabel={SEARCH_COPY.loaderRow}
            value={filters.loader === null ? LOADER_ANY : filters.loader}
            onChange={(v) => onFilters(withLoader(filters, v === LOADER_ANY ? null : v))}
            options={[{ value: LOADER_ANY, label: SEARCH_COPY.loaderAny }, ...FILTER_LOADERS.map((l) => ({ value: l, label: LOADER_NAME[l], dot: l }))]}
          />
        </div>
      )}
      <div className={styles.filterFoot}>
        <Button size="sm" variant="ghost" onClick={() => onFilters(resetPopoverFilters(filters))}>
          {SEARCH_COPY.reset}
        </Button>
      </div>
    </div>
  );
}
