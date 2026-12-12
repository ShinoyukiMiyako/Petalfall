// 自动分配内存的估算依据的繁体中文译表。

import { formatMemory } from "../domain/format";
import type { Copy } from "../lib/i18n";
import type * as zh from "./memory.zh-CN";

export const MEMORY_BASIS_COPY = {
  loaderVersion: (loader: string, mcVersion: string) => `${loader} ${mcVersion}`,
  mods: (count: number) => `${count} 個模組`,
  modpack: (mb: number) => `整合包推薦 ${formatMemory(mb)}`,
  distantHorizons: "Distant Horizons",
  summary: (parts: readonly string[], mb: number) => `${parts.join(" · ")}，建議 ${formatMemory(mb)}`,
  summaryBare: (mb: number) => `建議 ${formatMemory(mb)}`,
  cap: {
    physical: (need: number, limit: number) => `需要 ${formatMemory(need)}，本機最多可配置 ${formatMemory(limit)}（實體記憶體總量）`,
    java_32bit: (need: number, limit: number) => `需要 ${formatMemory(need)}，本機最多可配置 ${formatMemory(limit)}（32 位元 Java 的上限）`,
  },
  withCap: (summary: string, cap: string) => `${summary}。${cap}`,
  capNotice: (cap: string) => `${cap}，記憶體可能不足。`,
} satisfies Copy<typeof zh.MEMORY_BASIS_COPY>;
