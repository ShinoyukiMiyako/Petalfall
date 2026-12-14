// Java 分区的推导：哪些主版本有实例在用、本机缺哪些、默认 Java 的提醒、重新扫描前后的差异、手动添加的记录、
// 版本号的写法、显卡卡片的说明。纯函数。

import type { InstanceSummary } from "../../domain/adapt";
import { JAVA_AUTO } from "../../domain/adapt";
import { samePath } from "../../domain/paths";
import { runtimeComplete } from "../../domain/rules";
import type { GpuAdapterDto, GpuAdaptersDto, JavaInstallationDto, JavaVersionDto } from "../../state/queries/catalog";
import { JAVA_COPY } from "./game-copy";

export type JavaNote =
  | { kind: "pinned" }
  /** 固定的路径已不在扫描结果里：跟随全局的实例启动时会按这个路径找 Java 并失败，不会悄悄改用别的。 */
  | { kind: "pinnedMissing"; path: string }
  /** remedy 是缺的主版本怎样补上。固定了默认 Java 时启动一律按固定路径走，自动下载开着也不会下。 */
  | { kind: "missing"; majors: number[]; remedy: "auto" | "manual" | "pinned" }
  | { kind: "bits32" };

/** 主版本降序；同主版本按小版本、安全更新号、紧急修复号降序，路径兜底保证顺序稳定。 */
export function sortRuntimes(list: readonly JavaInstallationDto[]): JavaInstallationDto[] {
  return [...list].sort(
    (a, b) =>
      b.version.major - a.version.major ||
      b.version.minor - a.version.minor ||
      b.version.security - a.version.security ||
      b.version.patch - a.version.patch ||
      a.path.localeCompare(b.path),
  );
}

/**
 * 运行时的版本号。Java 8 及更早的写成 8u51：同一页上托管 Java 的更新一行按 Mojang 清单写成 8u40 → 8u51，这里照
 * `java -version` 写成 1.8.0_51 的话，读起来像两个不同的版本。9 起两边写法相同，照原样。
 */
export function javaVersionText(version: JavaVersionDto): string {
  return version.major <= 8 ? `${version.major}u${version.build}` : version.raw;
}

/** 实例要求的主版本，去重降序；识别不出游戏版本的实例不计。 */
export function majorsInUse(instances: readonly InstanceSummary[]): number[] {
  const set = new Set<number>();
  for (const inst of instances) if (inst.javaMajor !== null) set.add(inst.javaMajor);
  return [...set].sort((a, b) => b - a);
}

export function instancesNeeding(instances: readonly InstanceSummary[], major: number): InstanceSummary[] {
  return instances.filter((i) => i.javaMajor === major);
}

/** 有实例要、本机一个完整的都没有的主版本。 */
export function missingMajors(instances: readonly InstanceSummary[], runtimes: readonly JavaInstallationDto[]): number[] {
  const present = new Set(runtimes.filter(runtimeComplete).map((r) => r.version.major));
  return majorsInUse(instances).filter((m) => !present.has(m));
}

/**
 * 「下载运行时」下拉没手动选过时的主版本：缺的里最高的，都不缺时实例要求里最高的，没有实例要求时为 null。
 * 一次成功的扫描都还没有时 runtimes 为 undefined：说不出缺哪个，按都不缺算。
 */
export function defaultDownloadMajor(instances: readonly InstanceSummary[], runtimes: readonly JavaInstallationDto[] | undefined): number | null {
  const missing = runtimes === undefined ? [] : missingMajors(instances, runtimes);
  const candidates = missing.length > 0 ? missing : majorsInUse(instances);
  return candidates.length > 0 ? candidates[0] : null;
}

/** 已有完整的托管运行时；不完整的不算装了，重新下载就是修复。 */
export function hasManaged(runtimes: readonly JavaInstallationDto[], major: number): boolean {
  return runtimes.some((r) => r.source === "managed" && r.version.major === major && runtimeComplete(r));
}

/** 不完整的运行时不能选作默认 Java；已经是当前默认值的除外，照常显示为选中，让人看清现状。 */
export function selectableAsDefault(runtime: JavaInstallationDto, current: string): boolean {
  return runtimeComplete(runtime) || samePath(runtime.path, current);
}

export interface ManualJava {
  path: string;
  /** 这次探测里识别出的那一项；识别不出（文件被移走、换成了别的东西）为 null。 */
  runtime: JavaInstallationDto | null;
}

/** 手动添加的记录配上探测结果。按路径不分大小写配对，不看来源：同一路径被托管目录先认领时来源写托管。 */
export function manualJavas(extraPaths: readonly string[], runtimes: readonly JavaInstallationDto[]): ManualJava[] {
  return extraPaths.map((path) => {
    const found = runtimes.find((r) => samePath(r.path, path));
    return { path, runtime: found === undefined ? null : found };
  });
}

export type GpuSummary =
  | { kind: "switchable"; highPerformance: GpuAdapterDto; powerSaving: GpuAdapterDto }
  | { kind: "single"; adapter: GpuAdapterDto }
  /** 没有硬件显卡，或几块显卡里两种偏好挑的是同一块：说不出会换到哪块。 */
  | { kind: "other" };

export function gpuSummary(dto: GpuAdaptersDto): GpuSummary {
  if (dto.switchable) {
    const highPerformance = dto.adapters.find((a) => a.high_performance);
    const powerSaving = dto.adapters.find((a) => a.power_saving);
    if (highPerformance === undefined || powerSaving === undefined) {
      throw new Error("显卡信息自相矛盾：标了可切换，却找不到高性能或省电偏好的首选");
    }
    return { kind: "switchable", highPerformance, powerSaving };
  }
  if (dto.adapters.length === 1) return { kind: "single", adapter: dto.adapters[0] };
  return { kind: "other" };
}

/** 默认 Java 指向的运行时；自动选择或路径已不在探测结果里时为 null。按路径规则比较：Windows 上只差大小写的是同一个文件。 */
export function selectedRuntime(defaultJava: string, runtimes: readonly JavaInstallationDto[]): JavaInstallationDto | null {
  if (defaultJava === JAVA_AUTO) return null;
  const found = runtimes.find((r) => samePath(r.path, defaultJava));
  return found === undefined ? null : found;
}

/** 按后果从重到轻排：一张卡片至多一条说明块，排在最前的那条写成说明块，其余逐行列在它下面。 */
export function javaNotes(defaultJava: string, runtimes: readonly JavaInstallationDto[], instances: readonly InstanceSummary[], autoDownload: boolean): JavaNote[] {
  const notes: JavaNote[] = [];
  const pinned = defaultJava !== JAVA_AUTO;
  const selected = selectedRuntime(defaultJava, runtimes);
  if (pinned) notes.push(selected === null ? { kind: "pinnedMissing", path: defaultJava } : { kind: "pinned" });
  const missing = missingMajors(instances, runtimes);
  if (missing.length > 0) notes.push({ kind: "missing", majors: missing, remedy: pinned ? "pinned" : autoDownload ? "auto" : "manual" });
  if (selected !== null && !selected.is_64bit) notes.push({ kind: "bits32" });
  return notes;
}

/** 运行时列表骨架在本次会话还没扫过时画几块：一台机器上常见的是一个自带的加一个托管的。 */
export const RUNTIME_SKELETON_DEFAULT = 2;
/** 骨架列表的行数上限：再多的位置留空。 */
export const RUNTIME_SKELETON_MAX = 6;

/** 运行时列表的骨架画几块（不含「自动选择」）：上次扫到几个就画几个，至多 RUNTIME_SKELETON_MAX 块。 */
export function runtimeSkeletonTiles(lastCount: number | null): number {
  if (lastCount === null) return RUNTIME_SKELETON_DEFAULT;
  if (!Number.isInteger(lastCount) || lastCount < 0) throw new Error(`运行时个数必须是非负整数，收到 ${lastCount}`);
  return Math.min(lastCount, RUNTIME_SKELETON_MAX);
}

export function joinMajors(majors: readonly number[]): string {
  return JAVA_COPY.majorList(majors);
}

/** 两次扫描之间按路径比较：新出现的与消失的运行时个数。 */
export function scanDiff(before: readonly JavaInstallationDto[], after: readonly JavaInstallationDto[]): { added: number; removed: number } {
  const was = new Set(before.map((r) => r.path));
  const now = new Set(after.map((r) => r.path));
  return { added: [...now].filter((p) => !was.has(p)).length, removed: [...was].filter((p) => !now.has(p)).length };
}
