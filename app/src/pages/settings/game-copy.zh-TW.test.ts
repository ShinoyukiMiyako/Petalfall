import { describe, expect, it } from "vitest";
import { autoJavaDesc, DISK_USAGE_COPY, HIDDEN_VERSIONS_COPY, NEW_INSTANCE_COPY } from "./copy";

describe("繁体界面的 Java 与依赖版本文案", () => {
  it("自动选择的说明按自动下载的开关换句尾，还没有实例时不列主版本", () => {
    expect(autoJavaDesc([21, 8], true)).toBe("依每個實例的遊戲版本選擇相符的主要版本：Java 21 / Java 8，缺少時自動下載。");
    expect(autoJavaDesc([], false)).toBe("依每個實例的遊戲版本選擇相符的主要版本，缺少時提示安裝。");
  });

  it("依赖版本的使用者：一个、两个直接写名字，更多时写前两个与总数", () => {
    expect(HIDDEN_VERSIONS_COPY.usedBy(["生存"])).toBe("「生存」使用中");
    expect(HIDDEN_VERSIONS_COPY.usedBy(["創造", "生存"])).toBe("「創造」「生存」使用中");
    expect(HIDDEN_VERSIONS_COPY.usedBy(["創造", "生存", "空島", "測試"])).toBe("「創造」「生存」等 4 個實例使用中");
  });

  it("挡住清理的版本按种类写明去处", () => {
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "生存", reason: "missing_parent", kind: "instance" })).toBe("「生存」：繼承的版本遺失，請在實例庫中修復或刪除此實例");
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "neoforge-21.1.1", reason: "missing_parent", kind: "base_version" })).toBe("「neoforge-21.1.1」：繼承的版本遺失，請先在「相依版本」中清理此版本");
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "fabric-loader-0.16.10-1.20.1", reason: "missing_parent", kind: "base_version_in_use" })).toBe(
      "「fabric-loader-0.16.10-1.20.1」：繼承的版本遺失，請在實例庫中修復或刪除繼承它的實例",
    );
    expect(DISK_USAGE_COPY.unresolvedLine({ id: "共用", reason: "version_json", kind: "linked" })).toBe("「共用」：無法讀取版本 JSON。此版本是 versions 資料夾中的目錄連接點，實例庫中不會顯示，請在該資料夾中修復或移除");
  });

  it("新实例默认设置使用台湾惯用语，来源与文件清单插值准确", () => {
    const now = 1_700_000_000_000;
    expect(NEW_INSTANCE_COPY.template).toBe("沿用預設設定");
    expect(NEW_INSTANCE_COPY.templateDesc).toContain("伺服器清單");
    expect(NEW_INSTANCE_COPY.source(now - 180_000, now)).toEqual({ before: "取自「", after: "」，3 分鐘前儲存" });
    expect(NEW_INSTANCE_COPY.source(null, now)).toEqual({ before: "取自「", after: "」" });
    expect(NEW_INSTANCE_COPY.files(["options.txt", "servers.dat"])).toBe("包含檔案：options.txt、servers.dat");
  });
});
