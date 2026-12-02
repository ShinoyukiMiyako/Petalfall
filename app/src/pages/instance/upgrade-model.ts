// 升级游戏版本弹窗的纯逻辑：目标怎么拼、是不是降级、每个 Mod 的去留（默认值与可选项）、按结论分组、
// 两种升级方式各自算哪些拦截项、主按钮的禁用原因，以及交给状态层的升级计划。弹窗只负责把这里的结论画出来。

import { cloneBlockerReason, LOADER_NAME, upgradeBlockerReason } from "../../copy/flows";
import { recommendedLoaderVersion, type GameVersion } from "../../domain/game-versions";
import type { LoaderKind } from "../../domain/types";
import type { LoadingView } from "../../lib/loading-gate";
import type { LoaderChoice, LoaderVersionDto } from "../../state/queries/catalog";
import type {
  CloneBlockerDto,
  ModMigrationDto,
  ModMigrationItemDto,
  UpgradeBlockerDto,
  UpgradePlan,
  UpgradePreviewDto,
  UpgradeTargetArg,
} from "../../state/queries/clone-upgrade";
import { UPGRADE_COPY } from "./upgrade-copy";

/** 资源查询此刻的样子，只取判断要用的两项。 */
interface Fetched<T> {
  status: "loading" | "ready" | "error";
  data?: T;
}

// ---------------------------------------------------------------- 目标

/** 选的加载器此游戏版本不支持时为 null，要玩家重选：不悄悄换成原版，换成原版会把全部 Mod 判成未适配。 */
export function effectiveLoader(version: GameVersion | undefined, loader: LoaderKind | null): LoaderKind | null {
  if (loader === null || loader === "vanilla" || version === undefined) return loader;
  return version.loaders.includes(loader) ? loader : null;
}

/** 玩家明确选过的加载器版本；只对选它时的加载器与游戏版本有效，换了任一个就回到推荐版。 */
export interface LoaderVersionPick {
  loader: LoaderChoice;
  mcVersion: string;
  version: string;
}

export function effectiveLoaderVersion(
  loader: LoaderKind | null,
  mcVersion: string | null,
  pick: LoaderVersionPick | null,
  available: readonly LoaderVersionDto[] | undefined,
): string | null {
  if (loader === null || loader === "vanilla" || mcVersion === null) return null;
  if (pick !== null && pick.loader === loader && pick.mcVersion === mcVersion) return pick.version;
  return available === undefined ? null : recommendedLoaderVersion(available);
}

/** 三项都定下来才拼得出目标；原版没有加载器版本。 */
export function upgradeTarget(mcVersion: string | null, loader: LoaderKind | null, loaderVersion: string | null): UpgradeTargetArg | null {
  if (mcVersion === null || loader === null) return null;
  if (loader === "vanilla") return { mc_version: mcVersion, loader: null, loader_version: null };
  if (loaderVersion === null) return null;
  return { mc_version: mcVersion, loader, loader_version: loaderVersion };
}

/** 目标为什么还拼不出来；拼得出为 undefined。 */
export function targetReason(
  mcVersion: string | null,
  loader: LoaderKind | null,
  loaderVersion: string | null,
  loaderVersions: Fetched<readonly LoaderVersionDto[]>,
): string | undefined {
  if (mcVersion === null) return UPGRADE_COPY.needVersion;
  if (loader === null) return UPGRADE_COPY.needLoader;
  if (loader === "vanilla" || loaderVersion !== null) return undefined;
  if (loaderVersions.status === "loading") return UPGRADE_COPY.loadingLoaderVersions;
  if (loaderVersions.status === "error") return UPGRADE_COPY.loaderVersionsFailed;
  return UPGRADE_COPY.noLoaderVersions(LOADER_NAME[loader], mcVersion);
}

/**
 * 版本下拉里列哪些：正式版，勾了「显示快照」再加快照；远古版本不列。keep 里的（当前版本、已选的目标）
 * 被筛掉时照样列出，下拉不显示成未选择，当前版本也总能看到。
 */
export function listedVersions(versions: readonly GameVersion[], showSnapshots: boolean, keep: readonly (string | null)[]): GameVersion[] {
  return versions.filter((v) => v.type === "release" || (showSnapshots && v.type === "snapshot") || keep.includes(v.id));
}

/** 目标早于当前：按清单顺序比（清单从新到旧排）。任一个不在清单里时判不了，不提示。 */
export function isDowngrade(versions: readonly GameVersion[], current: string | null, target: string): boolean {
  if (current === null) return false;
  const from = versions.findIndex((v) => v.id === current);
  const to = versions.findIndex((v) => v.id === target);
  return from >= 0 && to >= 0 && to > from;
}

// ---------------------------------------------------------------- 逐个 Mod 的去留

export type ModChoice = "update" | "disable" | "keep";

/** 一个 Mod 能选的去留，按「更新、停用、保留」排：查到目标版本的才能更新，已停用的不再列「停用」。 */
export function choiceOptions(item: ModMigrationItemDto): ModChoice[] {
  const options: ModChoice[] = [];
  if (item.migration.kind === "migrate") options.push("update");
  if (item.enabled) options.push("disable");
  options.push("keep");
  return options;
}

/** 默认：查到目标版本的更新，未适配的（仍启用时）停用，其余保留。 */
export function defaultChoice(item: ModMigrationItemDto): ModChoice {
  if (item.migration.kind === "migrate") return "update";
  if (item.migration.kind === "unadapted" && item.enabled) return "disable";
  return "keep";
}

/** 玩家选过的去留；换了目标后选过的那一项已不可选（不再有可更新的版本）时回到默认。 */
export function effectiveChoice(item: ModMigrationItemDto, picked: ReadonlyMap<string, ModChoice>): ModChoice {
  const choice = picked.get(item.file_name);
  return choice !== undefined && choiceOptions(item).includes(choice) ? choice : defaultChoice(item);
}

type MigrationKind = ModMigrationDto["kind"];

export const GROUP_ORDER: readonly MigrationKind[] = ["migrate", "keep", "unadapted", "unidentified", "lookup_failed"];

export interface ModGroup {
  kind: MigrationKind;
  items: ModMigrationItemDto[];
}

/** 按结论分组，组按 GROUP_ORDER 排、空组不列；组内沿用预检的次序（按文件名）。 */
export function groupMods(items: readonly ModMigrationItemDto[]): ModGroup[] {
  return GROUP_ORDER.map((kind) => ({ kind, items: items.filter((item) => item.migration.kind === kind) })).filter((group) => group.items.length > 0);
}

// ---------------------------------------------------------------- 拦截项

export type UpgradeBlockerItem = { source: "upgrade"; blocker: UpgradeBlockerDto } | { source: "clone"; blocker: CloneBlockerDto };

/**
 * 这种升级方式下拦着的问题。就地升级只看升级的；在副本上升级先复制，复制的拦截项排在前面，
 * 别的实例依赖的是原实例而不是副本，has_dependents 不算；两边都报未就绪时只留复制的那一条，免得同一句写两遍。
 */
export function blockersFor(preview: UpgradePreviewDto, cloneFirst: boolean): UpgradeBlockerItem[] {
  const upgrade = preview.blockers.map((blocker): UpgradeBlockerItem => ({ source: "upgrade", blocker }));
  if (!cloneFirst) return upgrade;
  const clone = preview.clone.blockers.map((blocker): UpgradeBlockerItem => ({ source: "clone", blocker }));
  const cloneNotReady = preview.clone.blockers.some((b) => b.kind === "not_ready");
  const rest = upgrade.filter((item) => item.blocker.kind !== "has_dependents" && !(cloneNotReady && item.blocker.kind === "not_ready"));
  return [...clone, ...rest];
}

export function blockerReason(item: UpgradeBlockerItem): string {
  return item.source === "upgrade" ? upgradeBlockerReason(item.blocker) : cloneBlockerReason(item.blocker);
}

// ---------------------------------------------------------------- 主按钮与计划

export interface SubmitState {
  /** 实例此刻不能升级的原因（与菜单项同一条）。 */
  lockReason: string | undefined;
  /** 目标还拼不出来的原因（见 targetReason）。 */
  targetReason: string | undefined;
  /** 已摆出来的这一份预检；加载门还亮着加载态时按 loading 算。 */
  preview: Fetched<UpgradePreviewDto>;
  cloneFirst: boolean;
  /** 副本名称的校验错误；就地升级时不看。 */
  nameError: string | null;
}

/** 主按钮此刻为什么不能点：实例被锁、目标没选完、预检没回来或失败、有拦截项、副本名不合法，依次取第一条。 */
export function upgradeSubmitReason(state: SubmitState): string | undefined {
  if (state.lockReason !== undefined) return state.lockReason;
  if (state.targetReason !== undefined) return state.targetReason;
  if (state.preview.status === "loading") return UPGRADE_COPY.checkingReason;
  if (state.preview.status === "error" || state.preview.data === undefined) return UPGRADE_COPY.previewFailedReason;
  const blockers = blockersFor(state.preview.data, state.cloneFirst);
  if (blockers.length > 0) return blockerReason(blockers[0]);
  if (state.cloneFirst && state.nameError !== null) return state.nameError;
  return undefined;
}

/**
 * 交给状态层的升级计划。目标取预检报的那一个（玩家确认的就是它）；选「更新」的进 migrations，选「停用」的进 disable，
 * 每个 Mod 只取一种去留，两边自然不相交。cloneAs 为 null 是就地升级。
 */
export function planFromChoices(preview: UpgradePreviewDto, choices: ReadonlyMap<string, ModChoice>, cloneAs: string | null): UpgradePlan {
  const migrations: UpgradePlan["migrations"] = [];
  const disable: string[] = [];
  for (const item of preview.mods) {
    const choice = effectiveChoice(item, choices);
    if (choice === "update") {
      if (item.migration.kind !== "migrate") throw new Error(`${item.file_name} 没有可更新到的版本，却选了更新`);
      migrations.push({ file_name: item.file_name, mod_version_id: item.migration.to.version_id });
    } else if (choice === "disable") {
      disable.push(item.file_name);
    }
  }
  const { mc_version, loader, loader_version } = preview.target;
  return { id: preview.id, target: { mc_version, loader, loader_version }, migrations, disable, cloneAs };
}

// ---------------------------------------------------------------- 预检区

/**
 * 预检区此刻画什么。held 是上一份已经摆出来的结果：换目标后新结果回来之前继续摆着它（加载门亮出加载态后压暗），
 * 不先塌成加载态再撑开。新结果、失败都要等加载门放行（骨架至少停留的那段时间）才换上。
 * stale 只管压暗（等待期不压，回得快时不闪）；busy 从换目标那一刻起就标：摆着的是上一个目标的结果，读屏不能把它当成这一次的。
 */
export function checkView<T>(gate: LoadingView, preview: Fetched<T>, held: T | null): { view: LoadingView; shown: T | null; failed: boolean; stale: boolean; busy: boolean } {
  const settled = gate === "content";
  const shown = settled ? (preview.status === "ready" && preview.data !== undefined ? preview.data : null) : held;
  const failed = settled && preview.status === "error";
  return { view: shown !== null || failed ? "content" : gate, shown, failed, stale: gate === "skeleton" && shown !== null, busy: !settled && shown !== null };
}
