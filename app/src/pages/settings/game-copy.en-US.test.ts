import { describe, expect, it } from "vitest";
import { autoJavaDesc, DISK_USAGE_COPY, HIDDEN_VERSIONS_COPY, ISOLATION_OPTIONS, JAVA_COPY, NEW_INSTANCE_COPY } from "./copy";
import { joinMajors } from "./java-model";

const GB = 1024 ** 3;

describe("英文界面的 Java 与依赖版本文案", () => {
  it("自动选择的说明按自动下载的开关换后一句，还没有实例时不列主版本", () => {
    expect(autoJavaDesc([21, 8], true)).toBe("Uses the major version that matches each instance's game version (Java 21, Java 8). Missing versions are downloaded automatically.");
    expect(autoJavaDesc([], false)).toBe("Uses the major version that matches each instance's game version. If one is missing, you'll be prompted to install it.");
  });

  it("缺少的主版本用 and 连成一串", () => {
    expect(joinMajors([8])).toBe("Java 8");
    expect(JAVA_COPY.missingManual(joinMajors([25, 8]))).toBe("Missing Java 25 and Java 8. Affected instances will fail to launch. Download manually below, or turn on “Download Java automatically”.");
  });

  it("依赖版本的使用者：一个、两个直接写名字，更多时写前两个与其余个数", () => {
    expect(HIDDEN_VERSIONS_COPY.usedBy(["Survival"])).toBe("Used by “Survival”");
    expect(HIDDEN_VERSIONS_COPY.usedBy(["Creative", "Survival"])).toBe("Used by “Creative” and “Survival”");
    expect(HIDDEN_VERSIONS_COPY.usedBy(["Creative", "Survival", "SkyBlock", "Test"])).toBe("Used by “Creative”, “Survival”, and 2 more");
  });

  it("依赖版本的个数分单复数，有可清理的写进同一句", () => {
    expect(HIDDEN_VERSIONS_COPY.summary(1, GB)).toBe("1 version, 1.0 GB in total");
    expect(HIDDEN_VERSIONS_COPY.summaryWithUnused(5, 3 * GB, 2, GB)).toBe("5 versions, 3.0 GB in total, including 2 that no instance uses (1.0 GB)");
    expect(HIDDEN_VERSIONS_COPY.confirmLabel(1)).toBe("Clean up 1 version");
    expect(HIDDEN_VERSIONS_COPY.confirmLabel(2)).toBe("Clean up 2 versions");
  });

  it("挡住清理的版本按种类写明去处", () => {
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "Survival", reason: "missing_parent", kind: "instance" })).toBe("“Survival”: an inherited version is missing. Repair or delete this instance in the Library");
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "neoforge-21.1.1", reason: "missing_parent", kind: "base_version" })).toBe(
      "“neoforge-21.1.1”: an inherited version is missing. Clean up this version under “Base versions” first",
    );
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "fabric-loader-0.16.10-1.20.1", reason: "missing_parent", kind: "base_version_in_use" })).toBe(
      "“fabric-loader-0.16.10-1.20.1”: an inherited version is missing. Repair or delete the instances that inherit this version in the Library",
    );
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "Shared", reason: "version_json", kind: "linked" })).toBe(
      "“Shared”: the version JSON can't be read. This version is a directory junction in the versions folder and isn't shown in the Library. Repair or remove it in that folder",
    );
  });

  it("隔离档位的取值与说明对得上", () => {
    expect(ISOLATION_OPTIONS.map((o) => [o.value, o.label])).toEqual([
      ["disabled", "No isolation"],
      ["mod_loaders_only", "Modded only"],
      ["non_release_only", "Non-release only"],
      ["mod_loaders_and_non_release", "Modded and non-release"],
      ["all", "Full isolation"],
    ]);
  });

  it("新实例默认设置的来源与包含文件分单复数", () => {
    const now = 1_700_000_000_000;
    expect(NEW_INSTANCE_COPY.source(now - 180_000, now)).toEqual({ before: "From “", after: "”, saved 3 minutes ago" });
    expect(NEW_INSTANCE_COPY.source(null, now)).toEqual({ before: "From “", after: "”" });
    expect(NEW_INSTANCE_COPY.files(["options.txt"])).toBe("Included file: options.txt");
    expect(NEW_INSTANCE_COPY.files(["options.txt", "servers.dat"])).toBe("Included files: options.txt, servers.dat");
  });
});
