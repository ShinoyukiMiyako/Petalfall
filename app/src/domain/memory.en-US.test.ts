// 内存估算依据的英文句子。
import { expect, it } from "vitest";
import { MEMORY_BASIS_COPY } from "../copy/memory";
import type { MemoryAdviceDto, MemoryNeedFactor } from "../ipc/system";
import { memoryBasis } from "./memory";

const FORGE: Parameters<typeof memoryBasis>[1] = { status: "ready", loader: "forge", extraLoaders: [], mcVersion: "1.20.1" };
const MODDED: MemoryNeedFactor = { kind: "base", loader: "modded", mb: 2765 };

function advice(factors: MemoryNeedFactor[], needMb: number, limit: MemoryAdviceDto["limit"]): MemoryAdviceDto {
  return { total_mb: 8192, available_mb: 4096, version_id: "pack", need_mb: needMb, limit, recommended_mb: Math.min(needMb, limit.mb), factors };
}

it("片段用间隔号连着，整句按英文标点收尾，Mod 数分单复数", () => {
  const physical = { mb: 8192, reason: "physical" } as const;
  expect(memoryBasis(advice([MODDED, { kind: "mods", count: 120, mb: 2457 }], 5632, physical), FORGE).sentence).toBe("Forge 1.20.1 · 120 mods, 5.5 GB recommended");
  expect(memoryBasis(advice([MODDED, { kind: "mods", count: 1, mb: 20 }], 3072, physical), FORGE).sentence).toBe("Forge 1.20.1 · 1 mod, 3 GB recommended");
  expect(memoryBasis(advice([MODDED], 3072, physical), null).sentence).toBe("3 GB recommended");
});

it("被封顶时按上限的来由各一句，警示条在后面另起一句", () => {
  const mods: MemoryNeedFactor = { kind: "mods", count: 1100, mb: 10437 };
  const physical = memoryBasis(advice([MODDED, mods], 13312, { mb: 8192, reason: "physical" }), FORGE);
  expect(physical.sentence).toBe("Forge 1.20.1 · 1100 mods, 8 GB recommended. Needs 13 GB, but this computer can allocate at most 8 GB (total physical memory)");
  const java32 = memoryBasis(advice([MODDED, mods], 13312, { mb: 1024, reason: "java_32bit" }), FORGE);
  if (java32.cap === null) throw new Error("需求高于上限时应说明封顶");
  expect(MEMORY_BASIS_COPY.capNotice(java32.cap)).toBe("Needs 13 GB, but this computer can allocate at most 1 GB (32-bit Java limit). There may not be enough memory.");
});
