// 内存估算依据的繁体句子。
import { expect, it } from "vitest";
import { memoryBasis } from "./memory";

it("依据、建议值与封顶的来由都按繁体写", () => {
  const basis = memoryBasis(
    {
      total_mb: 8192,
      available_mb: 4096,
      version_id: "pack",
      need_mb: 13312,
      limit: { mb: 8192, reason: "physical" },
      recommended_mb: 8192,
      factors: [
        { kind: "base", loader: "modded", mb: 2765 },
        { kind: "mods", count: 1100, mb: 10437 },
      ],
    },
    { status: "ready", loader: "neoforge", extraLoaders: [], mcVersion: "1.21.1" },
  );
  expect(basis.sentence).toBe("NeoForge 1.21.1 · 1100 個模組，建議 8 GB。需要 13 GB，本機最多可配置 8 GB（實體記憶體總量）");
});
