import { describe, expect, it } from "vitest";
import { autoJavaDesc, HIDDEN_VERSIONS_COPY } from "./copy";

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
});
