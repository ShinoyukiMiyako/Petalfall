// 设置页读取其他启动器版本设置的入口与弹窗，文案的简体中文源表。只放文字。产品名一律经 APP_NAME 拼入。

import { APP_NAME } from "../../lib/app-info";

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
