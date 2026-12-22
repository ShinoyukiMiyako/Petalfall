import { describe, expect, it } from "vitest";
import { canPlaceMods, planLocalFiles, type IdentifiedFile } from "./local-files";

const file = (path: string, kind: IdentifiedFile["kind"], folder: string | null = null): IdentifiedFile => ({ path, kind, folder });

it("Mod 只放进不在安装中的加载器实例，保留原来的顺序", () => {
  const instances = [
    { status: "installing", loader: "fabric" },
    { status: "ready", loader: "forge" },
    { status: "ready", loader: "vanilla" },
    { status: "ready", loader: "quilt" },
  ] as const;
  expect(instances.filter(canPlaceMods)).toEqual([instances[1], instances[3]]);
});

describe("planLocalFiles", () => {
  it("整合包与存档只取第一个，其余记为没处理", () => {
    expect(planLocalFiles([file("a.zip", "modpack"), file("b.mrpack", "modpack")])).toEqual({ action: { kind: "modpack", file: "a.zip" }, skipped: ["b.mrpack"], refused: [] });
    expect(planLocalFiles([file("w1.zip", "world"), file("w2.zip", "world")])).toEqual({ action: { kind: "place", place: { kind: "world", file: "w1.zip" } }, skipped: ["w2.zip"], refused: [] });
  });

  it("资源包与光影一起放，数据包一起放", () => {
    expect(planLocalFiles([file("r.zip", "resource_pack"), file("s.zip", "shader")]).action).toEqual({
      kind: "place",
      place: {
        kind: "packs",
        files: [
          { path: "r.zip", kind: "resource_pack" },
          { path: "s.zip", kind: "shader" },
        ],
      },
    });
    expect(planLocalFiles([file("d1.zip", "data_pack"), file("d2.zip", "data_pack")]).action).toEqual({ kind: "place", place: { kind: "data_packs", files: ["d1.zip", "d2.zip"] } });
  });

  it("分属不止一处时一个都不处理，按出现的先后列出各是哪种", () => {
    expect(planLocalFiles([file("d.zip", "data_pack"), file("w.zip", "world"), file("s.zip", "shader"), file("w2.zip", "world")])).toEqual({
      action: { kind: "mixed", groups: ["data_packs", "world", "packs"] },
      skipped: [],
      refused: [],
    });
  });

  it("认不出、读不了与包在下一层文件夹里的不能导入，不影响其余的分组", () => {
    const wrapped = file("wrapped.zip", "data_pack", "Terralith");
    const unknown = file("notes.zip", "unknown");
    const broken = file("half.zip", "unreadable");
    expect(planLocalFiles([wrapped, file("w.zip", "world"), unknown, broken])).toEqual({
      action: { kind: "place", place: { kind: "world", file: "w.zip" } },
      skipped: [],
      refused: [wrapped, unknown, broken],
    });
    expect(planLocalFiles([unknown])).toEqual({ action: null, skipped: [], refused: [unknown] });
  });
});
