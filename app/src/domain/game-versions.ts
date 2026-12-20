// 游戏版本清单与加载器版本的整理：新建实例与升级游戏版本都按同一份规则列版本、挑推荐的加载器版本。

import type { LoaderChoice, LoaderVersionDto, ManifestDto, ManifestWire } from "../ipc/instances";
import { errorRecordText } from "../state/errors";
import { knownReleaseType, type ReleaseType } from "./adapt";
import { NEOFORGE_RUNS_FORGE_ON } from "./runnable-loaders";

export interface GameVersion {
  id: string;
  type: ReleaseType;
  /** 发布时刻（毫秒时间戳）。 */
  releasedAt: number;
  /** 可装的加载器，按 Fabric、Quilt、Forge、NeoForge 的顺序；原版不在其中、恒可选。 */
  loaders: readonly LoaderChoice[];
}

/** 官方清单新增的类型不能让新建流程打不开：归到快照，确认时多一句提醒，也不会被当成正式版推荐。 */
function manifestReleaseType(id: string, value: string): ReleaseType {
  const known = knownReleaseType(value);
  if (known !== null) return known;
  console.warn(`版本 ${id} 的类型 ${value} 没见过，按快照显示`);
  return "snapshot";
}

/** 拉取失败的原因按界面语言写成一句，页面拿到的就是字符串。 */
export function manifestFromWire(manifest: ManifestWire): ManifestDto {
  return {
    ...manifest,
    loader_errors: manifest.loader_errors.map(({ loader, ...error }) => ({ loader, message: errorRecordText(error) })),
    fetch_error: manifest.fetch_error === null ? null : errorRecordText(manifest.fetch_error),
  };
}

export function gameVersionsFromManifest(manifest: ManifestDto): GameVersion[] {
  return manifest.versions.map((v) => {
    const releasedAt = Date.parse(v.release_time);
    if (Number.isNaN(releasedAt)) throw new Error(`版本 ${v.id} 的发布时间读不出来：${v.release_time}`);
    return { id: v.id, type: manifestReleaseType(v.id, v.release_type), releasedAt, loaders: v.loaders };
  });
}

const PRESELECT_ORDER: readonly LoaderChoice[] = ["fabric", "neoforge", "forge", "quilt"];

/**
 * 1.20.1 的 NeoForge 刚从 Forge 分出来，这一版的大型 Mod 仍以 Forge 为准；别的版本上 NeoForge 是 Forge 的继任者，排在它前面。
 */
const PRESELECT_ORDER_AT_FORK: readonly LoaderChoice[] = ["fabric", "forge", "neoforge", "quilt"];

/** 替玩家预选的加载器：这个游戏版本装得了、又在 among 里的第一个；一个都没有为 null。 */
export function preselectedLoader(version: GameVersion, among: readonly string[] | "any"): LoaderChoice | null {
  const order = version.id === NEOFORGE_RUNS_FORGE_ON ? PRESELECT_ORDER_AT_FORK : PRESELECT_ORDER;
  const found = order.find((loader) => version.loaders.includes(loader) && (among === "any" || among.includes(loader)));
  return found === undefined ? null : found;
}

/** 推荐版本：最新的稳定版；没有稳定版时取最新的；列表为空（没有适配这个游戏版本的）为 null。 */
export function recommendedLoaderVersion(list: readonly LoaderVersionDto[]): string | null {
  const stable = list.find((v) => v.stable);
  if (stable !== undefined) return stable.version;
  return list.length > 0 ? list[0].version : null;
}
