// 版本相关的纯函数：版本行的游戏版本摘要、「能装进我的实例」的判断、装得了这个 Mod 的新实例该怎么选、支持版本的排序。

import type { InstanceSummary } from "../../domain/adapt";
import { preselectedLoader, type GameVersion } from "../../domain/game-versions";
import { runnableLoaders } from "../../domain/runnable-loaders";
import type { ModLoader, ModVersionInfo, ResourceType } from "../../state/queries/discover";
import { DETAIL_COPY } from "./copy";

/** 最多列出的不连续版本数。 */
const LIST_HEAD = 3;

/**
 * 版本行的游戏版本摘要。releases 为版本清单里的正式版（新到旧）：给出的版本在其中连成一段时写「旧 – 新」，
 * 否则列前 3 个再写「等 n 个」。清单还没到（null）或含有清单外的版本（快照）时按不连续处理。
 */
export function gameVersionSummary(gameVersions: readonly string[], releases: readonly string[] | null): string {
  if (gameVersions.length === 0) return "";
  const unique = [...new Set(gameVersions)];
  if (releases !== null) {
    const indices = unique.map((v) => releases.indexOf(v));
    if (indices.every((i) => i >= 0)) {
      const sorted = [...indices].sort((a, b) => a - b);
      const contiguous = sorted.every((idx, k) => k === 0 || idx === sorted[k - 1] + 1);
      const newest = releases[sorted[0]];
      const oldest = releases[sorted[sorted.length - 1]];
      if (contiguous) return sorted.length === 1 ? newest : `${oldest} – ${newest}`;
      const ordered = sorted.map((i) => releases[i]);
      return listHead(ordered);
    }
  }
  return listHead(unique);
}

function listHead(versions: readonly string[]): string {
  return versions.length > LIST_HEAD ? DETAIL_COPY.manyGameVersions(versions.slice(0, LIST_HEAD), versions.length) : DETAIL_COPY.gameVersionList(versions);
}

/** 区分加载器的资源类型：资源包、光影、数据包与加载器无关，只看游戏版本。 */
function loaderMatters(type: ResourceType): boolean {
  return type === "mod" || type === "modpack";
}

/**
 * 这个版本合不合某个实例的游戏版本与加载器，不管实例此刻能不能动：游戏版本对上（平台没标注视为不限），Mod 与整合包还要
 * 加载器对得上（同样没标注视为不限）。
 * Mod 认实例能跑的全部加载器，与后端落位判定同一条规则：只标 fabric 的版本也能装进 Quilt 实例，只标 forge 的也能装进
 * 1.20.1 的 NeoForge 实例。整合包只认实例自己的那一家：借用说的是实例的加载器能加载另一家写的 Mod，整合包导入后按它自己
 * 声明的加载器新建实例，不装进这个实例。
 * 与后端兼容判定「缺元数据的维度不算不匹配」同一口径。
 */
export function suitsInstance(version: ModVersionInfo, instance: InstanceSummary, type: ResourceType): boolean {
  if (instance.mcVersion === null) return false;
  const gameOk = version.game_versions.length === 0 || version.game_versions.includes(instance.mcVersion);
  if (!gameOk) return false;
  if (!loaderMatters(type) || version.loaders.length === 0) return true;
  if (type === "mod") {
    const runnable: readonly ModLoader[] = runnableLoaders(instance.loader, instance.mcVersion);
    return version.loaders.some((l) => runnable.includes(l));
  }
  return instance.loader !== "vanilla" && version.loaders.some((l) => l === instance.loader);
}

/** 这个版本能不能装进某个就绪实例。 */
export function fitsInstance(version: ModVersionInfo, instance: InstanceSummary, type: ResourceType): boolean {
  return instance.status === "ready" && suitsInstance(version, instance, type);
}

export function fitsAnyInstance(version: ModVersionInfo, instances: readonly InstanceSummary[], type: ResourceType): boolean {
  return instances.some((inst) => fitsInstance(version, inst, type));
}

/** 新建一个装得了某个 Mod 的实例该选的游戏版本，与这个游戏版本上 Mod 支持的加载器。 */
export interface ModHome {
  mcVersion: string;
  loaders: readonly string[];
}

/**
 * 装得了这个 Mod 的新实例该怎么选；挑不出（没有一个版本标全了游戏版本与加载器，或标的在清单里都装不了）为 null。
 * versions 是可以装的 Mod 版本：选定了具体版本时只有那一个。games 是版本清单，新到旧。
 * 先看 preferred（玩家正在用的那个实例的游戏版本）：手上只有原版实例的玩家多半想在同一个版本上加 Mod。Mod 没有适配它的，
 * 取有正式发布的版本适配的最新正式版；再没有才放宽到测试版的 Mod 与快照。
 */
export function homeForMod(versions: readonly ModVersionInfo[], games: readonly GameVersion[], preferred: string | null): ModHome | null {
  const pick = (pool: readonly ModVersionInfo[], among: readonly GameVersion[]): ModHome | null => {
    const loadersOf = new Map<string, Set<string>>();
    for (const v of pool) {
      for (const game of v.game_versions) {
        const loaders = loadersOf.get(game) ?? new Set<string>();
        for (const loader of v.loaders) loaders.add(loader);
        loadersOf.set(game, loaders);
      }
    }
    for (const game of among) {
      const loaders = [...(loadersOf.get(game.id) ?? [])];
      if (preselectedLoader(game, loaders) !== null) return { mcVersion: game.id, loaders };
    }
    return null;
  };
  return (
    pick(versions, games.filter((g) => g.id === preferred)) ??
    pick(versions.filter((v) => v.release_channel === "release"), games.filter((g) => g.type === "release")) ??
    pick(versions, games)
  );
}

/** 支持的游戏版本按版本清单从新到旧；清单里没有的（快照、清单未到）保持平台给的相对顺序放在后面。 */
export function sortGameVersions(gameVersions: readonly string[], order: readonly string[] | null): string[] {
  const unique = [...new Set(gameVersions)];
  if (order === null) return unique;
  const known = unique.filter((v) => order.includes(v)).sort((a, b) => order.indexOf(a) - order.indexOf(b));
  const unknown = unique.filter((v) => !order.includes(v));
  return [...known, ...unknown];
}
