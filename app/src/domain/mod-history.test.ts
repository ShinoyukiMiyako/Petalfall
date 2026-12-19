import { expect, it } from "vitest";
import { updateVersions } from "./mod-history";

const update = (over: { from_version: string; from_version_number: string | null; to_version_number: string | null }) =>
  updateVersions({ kind: "update", id: "e1", at: 0, file_name: "sodium.jar", old_file: "sodium-old.jar", to_version: "v06", title: null, ...over });

it("有版本号写版本号，没有的写版本标识", () => {
  expect(update({ from_version: "v05", from_version_number: "0.5.0", to_version_number: "0.6.0" })).toEqual({ from: "0.5.0", to: "0.6.0" });
  expect(update({ from_version: "v05", from_version_number: null, to_version_number: null })).toEqual({ from: "v05", to: "v06" });
});

it("旧文件查不到来源：写未知", () => {
  expect(update({ from_version: "未知", from_version_number: null, to_version_number: "0.6.0" })).toEqual({ from: "未知", to: "0.6.0" });
});
