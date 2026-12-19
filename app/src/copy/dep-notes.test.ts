import { describe, expect, it } from "vitest";
import type { SkipNoteDto } from "../ipc/mods";
import { skipNoteText } from "./dep-notes";

describe("前置没有照办的说明", () => {
  it.each<[SkipNoteDto, string]>([
    [{ kind: "missing_project_id", file_name: "a.jar" }, "a.jar 的一条必需前置未提供工程标识，无法自动解析"],
    [{ kind: "pinned_gone", project: "Cloth Config", version_id: "v9" }, "前置 Cloth Config 指定的版本 v9 在平台上已不存在，未加入计划"],
    [{ kind: "no_compatible_version", project: "Cloth Config" }, "前置 Cloth Config 没有适配该实例的版本，未加入计划"],
    [{ kind: "project_gone", project: "Cloth Config" }, "前置 Cloth Config 在平台上已不存在，未加入计划"],
    [{ kind: "held_back", project: "Cloth Config", file_name: "a.jar" }, "前置 Cloth Config 已按更新设置保留现有版本，未更换为 a.jar 指定的版本"],
    [{ kind: "pin_older_than_installed", project: "Cloth Config", file_name: "a.jar" }, "前置 Cloth Config 已保留现有的较新版本，未更换为 a.jar 指定的旧版本"],
    [{ kind: "kept_existing", project: "Cloth Config", file_name: "a.jar" }, "前置 Cloth Config 的现有版本无法与 a.jar 指定的版本比较新旧，已保留现有版本"],
    [{ kind: "pin_incompatible", project: "Cloth Config", file_name: "a.jar" }, "a.jar 指定的前置 Cloth Config 版本不适配此实例，已改用适配的版本"],
    [{ kind: "optional" }, "可选前置 未标明工程的前置 未自动安装，需要时请手动添加"],
    [{ kind: "incompatible", file_name: "a.jar", project: "OptiFine" }, "a.jar 声明与 OptiFine 不兼容，未做任何处理"],
    [{ kind: "embedded", file_name: "a.jar", project: "Jar in Jar" }, "内嵌前置 Jar in Jar 已打包在 a.jar 内，无需单独安装"],
    [{ kind: "tool", project: "Mod Menu" }, "工具类关联 Mod Menu 未自动安装"],
    [{ kind: "requirer_changed", name: "Iris" }, "Iris 在补装前已更换版本或已移除，未安装它缺少的前置"],
  ])("$0.kind", (note, line) => {
    expect(skipNoteText(note)).toBe(line);
  });

  it("声明里没有工程标识的写成「未标明工程的前置」", () => {
    expect(skipNoteText({ kind: "incompatible", file_name: "a.jar", project: null })).toBe("a.jar 声明与 未标明工程的前置 不兼容，未做任何处理");
    expect(skipNoteText({ kind: "embedded", file_name: "a.jar", project: null })).toBe("内嵌前置 未标明工程的前置 已打包在 a.jar 内，无需单独安装");
    expect(skipNoteText({ kind: "tool", project: null })).toBe("工具类关联 未标明工程的前置 未自动安装");
  });
});
