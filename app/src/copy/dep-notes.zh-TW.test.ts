import { expect, it } from "vitest";
import { skipNoteText } from "./dep-notes";

it("没有照办的前置：有工程名的写名字，没有工程标识的另有称呼", () => {
  expect(skipNoteText({ kind: "no_compatible_version", project: "Cloth Config" })).toBe("前置 Cloth Config 沒有與此實例相容的版本，未加入計畫");
  expect(skipNoteText({ kind: "embedded", file_name: "a.jar", project: null })).toBe("內嵌前置 未標明專案的前置 已包含在 a.jar 內，不需另外安裝");
});
