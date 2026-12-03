import { describe, expect, it } from "vitest";
import type { InstanceSummary } from "../../domain/adapt";
import { checksModpackUpdate, followChecksModpackUpdate } from "./modpack-follow";

type Candidate = Pick<InstanceSummary, "modpack" | "placeholder" | "status">;

const base = (overrides: Partial<Candidate> = {}): Candidate => ({
  modpack: { platform: "modrinth", projectId: "1KVo5zza", versionId: "fo-641", name: "FO", version: "6.4.1" },
  placeholder: false,
  status: "ready",
  ...overrides,
});

describe("checksModpackUpdate", () => {
  it("放行 Modrinth 与 CurseForge 平台整合包，本地导入与非整合包不检查", () => {
    expect(checksModpackUpdate(base())).toBe(true);
    expect(
      checksModpackUpdate(
        base({ modpack: { platform: "curseforge", projectId: "396246", versionId: "5880001", name: "FO", version: "6.4.1" } }),
      ),
    ).toBe(true);
    expect(checksModpackUpdate(base({ modpack: { platform: null, projectId: null, versionId: null, name: "自制包", version: "1.0" } }))).toBe(false);
    expect(checksModpackUpdate(base({ modpack: null }))).toBe(false);
  });

  it("缺少工程或版本编号、占位实例或损坏实例不检查", () => {
    expect(checksModpackUpdate(base({ modpack: { platform: "curseforge", projectId: null, versionId: "1", name: "Pack", version: "1" } }))).toBe(false);
    expect(checksModpackUpdate(base({ modpack: { platform: "curseforge", projectId: "1", versionId: null, name: "Pack", version: "1" } }))).toBe(false);
    expect(checksModpackUpdate(base({ placeholder: true }))).toBe(false);
    expect(checksModpackUpdate(base({ status: "broken" }))).toBe(false);
  });

  it("followChecksModpackUpdate：只有提示与自动在打开实例页时自动检查", () => {
    expect(followChecksModpackUpdate("prompt")).toBe(true);
    expect(followChecksModpackUpdate("auto")).toBe(true);
    expect(followChecksModpackUpdate("none")).toBe(false);
    expect(followChecksModpackUpdate(undefined)).toBe(false);
  });
});
