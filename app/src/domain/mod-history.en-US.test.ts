import { expect, it } from "vitest";
import { updateVersions } from "./mod-history";

const update = (over: { from_version: string; from_version_number: string | null; to_version_number: string | null }) =>
  updateVersions({ kind: "update", id: "e1", at: 0, file_name: "sodium.jar", old_file: "sodium-old.jar", to_version: "v06", title: null, ...over });

it("英文界面：旧文件查不到来源时不露出后端的中文", () => {
  expect(update({ from_version: "未知", from_version_number: null, to_version_number: "0.6.0" })).toEqual({ from: "unknown version", to: "0.6.0" });
});
