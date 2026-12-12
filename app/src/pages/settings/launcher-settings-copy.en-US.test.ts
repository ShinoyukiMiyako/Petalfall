import { expect, it } from "vitest";
import type { MappedSettingsDto } from "../../state/queries/foreign";
import { LAUNCHER_SETTINGS_COPY, settingValue } from "./launcher-settings-copy";

const MAPPED: MappedSettingsDto = {
  memory_mb: 6144,
  java: null,
  jvm_args: "-XX:+UseZGC",
  resolution: { width: 1280, height: 720 },
  fullscreen: false,
  isolation: "enabled",
  description: null,
  ignored: [],
};

it("将写入的设置按种类写出取值，开关写 On、Off，参数原样，不写入的项为 null", () => {
  expect(settingValue("isolation", MAPPED)).toBe("On");
  expect(settingValue("fullscreen", MAPPED)).toBe("Off");
  expect(settingValue("memory_mb", MAPPED)).toBe("6 GB");
  expect(settingValue("resolution", MAPPED)).toBe("1280 × 720");
  expect(settingValue("jvm_args", MAPPED)).toBe("-XX:+UseZGC");
  expect(settingValue("java", MAPPED)).toBeNull();
});

it("实例与设置的个数分单复数", () => {
  expect(LAUNCHER_SETTINGS_COPY.writes(1)).toBe("1 setting to apply");
  expect(LAUNCHER_SETTINGS_COPY.writes(3)).toBe("3 settings to apply");
  expect(LAUNCHER_SETTINGS_COPY.applied(1)).toBe("Settings applied to 1 instance");
  expect(LAUNCHER_SETTINGS_COPY.applied(2)).toBe("Settings applied to 2 instances");
});
