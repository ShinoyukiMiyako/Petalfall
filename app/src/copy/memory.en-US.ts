// 自动分配内存的估算依据的英文译表。

import { formatMemory } from "../domain/format";
import type { Copy } from "../lib/i18n";
import type * as zh from "./memory.zh-CN";

export const MEMORY_BASIS_COPY = {
  loaderVersion: (loader: string, mcVersion: string) => `${loader} ${mcVersion}`,
  mods: (count: number) => (count === 1 ? "1 mod" : `${count} mods`),
  modpack: (mb: number) => `modpack suggests ${formatMemory(mb)}`,
  distantHorizons: "Distant Horizons",
  summary: (parts: readonly string[], mb: number) => `${parts.join(" · ")}, ${formatMemory(mb)} recommended`,
  summaryBare: (mb: number) => `${formatMemory(mb)} recommended`,
  cap: {
    physical: (need: number, limit: number) => `Needs ${formatMemory(need)}, but this computer can allocate at most ${formatMemory(limit)} (total physical memory)`,
    java_32bit: (need: number, limit: number) => `Needs ${formatMemory(need)}, but this computer can allocate at most ${formatMemory(limit)} (32-bit Java limit)`,
  },
  withCap: (summary: string, cap: string) => `${summary}. ${cap}`,
  capNotice: (cap: string) => `${cap}. There may not be enough memory.`,
} satisfies Copy<typeof zh.MEMORY_BASIS_COPY>;
