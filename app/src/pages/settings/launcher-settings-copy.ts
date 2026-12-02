// 设置页读取其他启动器版本设置的入口与弹窗文案。产品名一律经 APP_NAME 拼入。

import { formatMemory } from "../../domain/format";
import { APP_NAME } from "../../lib/app-info";
import type { MappedSettingsDto, SettingField, SettingsSource } from "../../state/queries/foreign";

export const LAUNCHER_SETTINGS_COPY = {
  /** 游戏目录卡里的入口，也是弹窗标题。 */
  entry: "读取 PCL、HMCL 版本设置",
  intro: `将 PCL、HMCL 中为各版本单独设置的版本隔离、最大内存、Java、JVM 参数与窗口写入当前游戏目录中同名实例的设置。已在${APP_NAME}中更改过的项保持不变。`,
  reading: "正在读取版本设置…",
  retry: "重试",
  listLabel: "各实例的版本设置",
  emptyTitle: "当前游戏目录中暂无 PCL 或 HMCL 的版本设置",
  emptyBody: "如需读取其他游戏目录，请先切换游戏目录。",
  writes: (n: number) => `将写入 ${n} 项`,
  upToDate: "无需写入",
  kept: (fields: readonly string[]) => `已保留${APP_NAME}中的设置：${fields.join("、")}`,
  ignoredTitle: "以下设置不迁移",
  ignoredItem: (key: string, reason: string) => `${key}：${reason}`,
  unreadable: "无法读取",
  on: "开启",
  off: "关闭",
  resolution: (width: number, height: number) => `${width} × ${height}`,
  cancel: "取消",
  submit: "写入设置",
  nothingToWrite: "暂无需要写入的设置",
  applied: (n: number) => `已写入 ${n} 个实例的设置`,
} as const;

/** 来源启动器的产品名，原样显示。 */
export const SETTINGS_SOURCE_LABEL: Readonly<Record<SettingsSource, string>> = {
  pcl: "PCL",
  hmcl: "HMCL",
};

/** 映射到的实例设置项，叫法与实例设置页一致。 */
export const SETTING_FIELD_LABEL: Readonly<Record<SettingField, string>> = {
  isolation: "版本隔离",
  memory_mb: "最大内存",
  java: "Java",
  jvm_args: "JVM 参数",
  resolution: "窗口大小",
  fullscreen: "全屏",
  description: "介绍",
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
