// Mod 页依赖检查的纯函数：把依赖体检的结果与列表行对成界面要画的内容。体检与列表各读一次，文件名按启用态对齐：
// 两次读取之间玩家可能刚启停过某个文件，体检里的 a.jar 与列表里的 a.jar.disabled 是同一个文件。

import type { DependencyRepairPlan, ModDependencyNode, ModDependencyReport } from "../../state/queries/instance";
import { enabledFileName, type ModRow } from "./model";

/** 缺前置的一项。disabledProviders 非空时前置装着、只是停用了：界面给「启用」而不是安装。 */
export interface MissingView {
  id: string;
  /** 要求方的显示名。 */
  requiredBy: string[];
  /** 能提供它、但已停用的文件（列表里的行，启用时按行取盘上的文件名）。 */
  disabledProviders: ModRow[];
  /** 「启用」要启用的那一份，见 providerToEnable；没有停用的提供方时为 null。 */
  enable: ModRow | null;
}

export interface VersionView {
  /** 列表项的唯一键：按后端去重元组（要求方文件名、id、约束、已装版本、提供方文件名）生成，不因显示名相同而撞车。 */
  key: string;
  id: string;
  /** 约束原文。 */
  constraint: string;
  /** 已安装的版本。 */
  found: string;
  provider: string;
  requiredBy: string;
}

export interface DuplicateView {
  id: string;
  /** 磁盘文件名：重复的几份显示名往往相同，只有文件名分得开。 */
  files: string[];
}

export interface DepsView {
  missing: MissingView[];
  versions: VersionView[];
  duplicates: DuplicateView[];
  /** 孤儿前置：卷宗记为被带入、此刻没有任何已装文件以它为前置。 */
  orphans: ModRow[];
  orphanBytes: number;
  /** 有缺前置没有停用的提供方，「安装缺少的前置」才有可装的。 */
  repairable: boolean;
}

/** 文件名（按启用态）到列表行。 */
function rowIndex(rows: readonly ModRow[]): ReadonlyMap<string, ModRow> {
  return new Map(rows.map((r) => [enabledFileName(r.fileName), r]));
}

/** 显示名：对上列表行取行名，对不上（两次读取之间文件刚被挪走）取文件名去掉扩展名。 */
function nameOf(index: ReadonlyMap<string, ModRow>, fileName: string): string {
  const row = index.get(enabledFileName(fileName));
  return row === undefined ? enabledFileName(fileName).replace(/\.jar$/i, "") : row.name;
}

/**
 * 要动手的文件取列表里的行，对不上的不列：它在下一次一并重读的列表与体检里就对上了，
 * 此刻按体检里的旧名字去启用或移除只会报找不到文件。
 */
function rowsOf(index: ReadonlyMap<string, ModRow>, fileNames: readonly string[]): ModRow[] {
  return fileNames.flatMap((f) => {
    const row = index.get(enabledFileName(f));
    return row === undefined ? [] : [row];
  });
}

function compareRowVersion(a: ModRow, b: ModRow): number {
  const va = a.version === null ? "" : a.version;
  const vb = b.version === null ? "" : b.version;
  return va.localeCompare(vb, undefined, { numeric: true }) || a.addedAt - b.addedAt;
}

/**
 * 停用的提供方里只挑一份来启用：体检把能提供这个 id 的停用文件全列出来，同一个 Mod 的几份停用副本一起启用就成了重复 Mod。
 * 顶层 mod id 就是这个 id 的文件优先，靠内嵌或 provides 提供它的外层 Mod 次之；同一档里取版本较新的一份，版本相同取加进来较晚的
 * （与崩溃页处理重复 Mod 时留下哪一份同一个比法）。
 */
function providerToEnable(id: string, providers: readonly ModRow[]): ModRow | null {
  if (providers.length === 0) return null;
  const key = id.toLowerCase();
  const direct = providers.filter((r) => r.modId !== null && r.modId.toLowerCase() === key);
  const pool = direct.length > 0 ? direct : providers;
  return pool.reduce((a, b) => (compareRowVersion(b, a) > 0 ? b : a));
}

export function depsView(report: ModDependencyReport, rows: readonly ModRow[]): DepsView {
  const index = rowIndex(rows);
  const missing: MissingView[] = [];
  const versions: VersionView[] = [];
  const duplicates: DuplicateView[] = [];
  for (const issue of report.issues) {
    switch (issue.kind) {
      case "missing": {
        const disabledProviders = rowsOf(index, issue.disabled_providers);
        missing.push({
          id: issue.id,
          requiredBy: issue.required_by.map((f) => nameOf(index, f)),
          disabledProviders,
          enable: providerToEnable(issue.id, disabledProviders),
        });
        break;
      }
      case "version_unsatisfied":
        versions.push({
          key: [issue.required_by, issue.id, issue.version, issue.found, issue.provider].join("\0"),
          id: issue.id,
          constraint: issue.version,
          found: issue.found,
          provider: nameOf(index, issue.provider),
          requiredBy: nameOf(index, issue.required_by),
        });
        break;
      case "duplicate":
        duplicates.push({ id: issue.id, files: issue.files });
        break;
    }
  }
  const orphans = rowsOf(index, report.orphans);
  return {
    missing,
    versions,
    duplicates,
    orphans,
    orphanBytes: orphans.reduce((sum, r) => sum + r.size, 0),
    repairable: missing.some((m) => m.disabledProviders.length === 0),
  };
}

/** 有要说的才出现依赖检查卡：没有问题、没有孤儿时不占位。 */
export function hasDepsFindings(view: DepsView): boolean {
  return view.missing.length > 0 || view.versions.length > 0 || view.duplicates.length > 0 || view.orphans.length > 0;
}

function nodeOf(report: ModDependencyReport, fileName: string): ModDependencyNode | undefined {
  const key = enabledFileName(fileName);
  return report.nodes.find((n) => enabledFileName(n.file_name) === key);
}

/**
 * 移除确认里「以此 Mod 为前置」的那些 Mod：按体检的 required_by，选中的一并移除的不算，显示名按出现顺序去重。
 * 体检里对不上某个选中的文件（两次读取之间刚加进来）时为 null，由调用方沿用卷宗的口径。
 */
export function dependentsOf(report: ModDependencyReport, rows: readonly ModRow[], selected: readonly ModRow[]): string[] | null {
  const index = rowIndex(rows);
  const chosen = new Set(selected.map((r) => enabledFileName(r.fileName)));
  const names: string[] = [];
  for (const row of selected) {
    const node = nodeOf(report, row.fileName);
    if (node === undefined) return null;
    for (const f of node.required_by) if (!chosen.has(enabledFileName(f))) names.push(nameOf(index, f));
  }
  return [...new Set(names)];
}

/** 关系弹窗里的一项。 */
export interface RelationEntry {
  fileName: string;
  name: string;
  enabled: boolean;
}

export interface ModRelations {
  /** 它的前置由哪些已装文件提供。 */
  requires: RelationEntry[];
  /** 以它为前置的已装文件。 */
  requiredBy: RelationEntry[];
  /** 它需要、但没有任何已装文件（启用或停用）提供的 mod id。 */
  missing: string[];
}

/** 某个文件的依赖关系；体检里没有这个文件时为 null。 */
export function modRelations(report: ModDependencyReport, rows: readonly ModRow[], row: ModRow): ModRelations | null {
  const node = nodeOf(report, row.fileName);
  if (node === undefined) return null;
  const index = rowIndex(rows);
  const enabledOf = (fileName: string): boolean => {
    const other = nodeOf(report, fileName);
    if (other === undefined) throw new Error(`依赖体检的关系指向不在节点里的文件 ${fileName}`);
    return other.enabled;
  };
  const entries = (files: readonly string[]): RelationEntry[] => files.map((f) => ({ fileName: f, name: nameOf(index, f), enabled: enabledOf(f) }));
  const own = enabledFileName(node.file_name);
  const missing = report.issues.flatMap((i) =>
    i.kind === "missing" && i.disabled_providers.length === 0 && i.required_by.some((f) => enabledFileName(f) === own) ? [i.id] : [],
  );
  return { requires: entries(node.requires), requiredBy: entries(node.required_by), missing };
}

/** 补装确认要列的内容。 */
export interface RepairSummary {
  /** 要重跑一次安装的要求方个数。 */
  targets: number;
  /** 将要安装的前置的显示名。 */
  prerequisites: string[];
  /** 下载总量；有一项平台没给大小时为 null。 */
  downloadBytes: number | null;
  /** 无法自动安装的 mod id，按出现顺序去重。 */
  unresolved: string[];
}

export function repairSummary(plan: DependencyRepairPlan): RepairSummary {
  let bytes: number | null = 0;
  for (const item of plan.items) bytes = bytes === null || item.version.file_size === null ? null : bytes + item.version.file_size;
  return {
    targets: plan.targets.length,
    prerequisites: plan.items.map((item) => (item.title !== null && item.title.trim() !== "" ? item.title : item.version.file_name.replace(/\.jar$/i, ""))),
    downloadBytes: bytes,
    unresolved: [...new Set(plan.unresolved.map((u) => u.id))],
  };
}
