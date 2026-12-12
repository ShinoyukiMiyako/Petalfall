import { expect, it } from "vitest";
import type { MappedSettingsDto } from "../../state/queries/foreign";
import { settingValue } from "./launcher-settings-copy";

const MAPPED: MappedSettingsDto = {
  memory_mb: null,
  java: null,
  jvm_args: null,
  resolution: null,
  fullscreen: true,
  isolation: "disabled",
  description: null,
  ignored: [],
};

it("开关类的设置写开启、关闭", () => {
  expect(settingValue("fullscreen", MAPPED)).toBe("開啟");
  expect(settingValue("isolation", MAPPED)).toBe("關閉");
});
