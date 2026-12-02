// 游戏版本清单与加载器版本的整理：新建实例与升级游戏版本都按同一份规则列版本、挑推荐的加载器版本。

import type { LoaderChoice, LoaderVersionDto, ManifestDto } from "../ipc/instances";
import { knownReleaseType, type ReleaseType } from "./adapt";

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

export function gameVersionsFromManifest(manifest: ManifestDto): GameVersion[] {
  return manifest.versions.map((v) => {
    const releasedAt = Date.parse(v.release_time);
    if (Number.isNaN(releasedAt)) throw new Error(`版本 ${v.id} 的发布时间读不出来：${v.release_time}`);
    return { id: v.id, type: manifestReleaseType(v.id, v.release_type), releasedAt, loaders: v.loaders };
  });
}

/** 推荐版本：最新的稳定版；没有稳定版时取最新的；列表为空（没有适配这个游戏版本的）为 null。 */
export function recommendedLoaderVersion(list: readonly LoaderVersionDto[]): string | null {
  const stable = list.find((v) => v.stable);
  if (stable !== undefined) return stable.version;
  return list.length > 0 ? list[0].version : null;
}
