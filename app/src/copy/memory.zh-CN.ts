// 自动分配内存的估算依据的简体中文源表。数值一律经 domain/format 的 formatMemory。

import { formatMemory } from "../domain/format";

export const MEMORY_BASIS_COPY = {
  /** 加载器名与游戏版本：「Forge 1.20.1」「原版 1.21.1」。 */
  loaderVersion: (loader: string, mcVersion: string) => `${loader} ${mcVersion}`,
  mods: (count: number) => `${count} 个 Mod`,
  modpack: (mb: number) => `整合包推荐 ${formatMemory(mb)}`,
  distantHorizons: "Distant Horizons",
  /** parts 是依据的片段，按展示顺序，至少一片。 */
  summary: (parts: readonly string[], mb: number) => `${parts.join(" · ")}，建议 ${formatMemory(mb)}`,
  /** 一个片段都写不出来时（摘要拿不到、又只知道装了加载器）只说建议值。 */
  summaryBare: (mb: number) => `建议 ${formatMemory(mb)}`,
  /** 被封顶时需要多少、本机最多给多少，按上限的来由分。 */
  cap: {
    physical: (need: number, limit: number) => `需要 ${formatMemory(need)}，本机最多可分配 ${formatMemory(limit)}（物理内存总量）`,
    java_32bit: (need: number, limit: number) => `需要 ${formatMemory(need)}，本机最多可分配 ${formatMemory(limit)}（32 位 Java 的上限）`,
  },
  withCap: (summary: string, cap: string) => `${summary}。${cap}`,
  capNotice: (cap: string) => `${cap}，内存可能不足。`,
} as const;
