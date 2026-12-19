// 设置页读取其他启动器版本设置的入口与弹窗文案。按界面语言选表；来源启动器的名字与取值的写法只写这一份。

import { formatMemory } from "../../domain/format";
import { selectCopy } from "../../lib/i18n";
import type { MappedSettingsDto, SettingField, SettingsSource } from "../../state/queries/foreign";
import * as enUS from "./launcher-settings-copy.en-US";
import * as zhCN from "./launcher-settings-copy.zh-CN";
import * as zhTW from "./launcher-settings-copy.zh-TW";

export const { LAUNCHER_SETTINGS_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/** 来源启动器的产品名，原样显示。 */
export const SETTINGS_SOURCE_LABEL: Readonly<Record<SettingsSource, string>> = {
  pcl: "PCL",
  hmcl: "HMCL",
};

/** 一项将写入的设置给人看的取值；这一项不写入时为 null。 */
export function settingValue(field: SettingField, mapped: MappedSettingsDto): string | null {
  const c = LAUNCHER_SETTINGS_COPY;
  switch (field) {
    case "isolation":
      return mapped.isolation === null ? null : mapped.isolation === "enabled" ? c.on : c.off;
    case "memory_mb":
      return mapped.memory_mb === null ? null : formatMemory(mapped.memory_mb);
    case "java":
      return mapped.java;
    case "jvm_args":
      return mapped.jvm_args;
    case "resolution":
      return mapped.resolution === null ? null : c.resolution(mapped.resolution.width, mapped.resolution.height);
    case "fullscreen":
      return mapped.fullscreen === null ? null : mapped.fullscreen ? c.on : c.off;
    case "description":
      return mapped.description;
  }
}
