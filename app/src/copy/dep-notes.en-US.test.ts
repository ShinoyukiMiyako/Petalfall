import { expect, it } from "vitest";
import { skipNoteText } from "./dep-notes";

it("没有照办的前置：有工程名的写名字，没有工程标识的另有称呼", () => {
  expect(skipNoteText({ kind: "no_compatible_version", project: "Cloth Config" })).toBe("Cloth Config wasn't added: it has no version compatible with this instance");
  expect(skipNoteText({ kind: "incompatible", file_name: "a.jar", project: "OptiFine" })).toBe("a.jar declares itself incompatible with OptiFine; nothing was changed");
  expect(skipNoteText({ kind: "incompatible", file_name: "a.jar", project: null })).toBe("a.jar declares itself incompatible with an unidentified dependency; nothing was changed");
});
