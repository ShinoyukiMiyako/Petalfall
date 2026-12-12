// 整合包来源平台的名称。产品专名，各种界面语言写法相同，不进译表；pack-follow、pack-source 的各语言表都引这里。

import type { Platform } from "../domain/types";

export const PLATFORM_NAME: Readonly<Record<Platform, string>> = {
  modrinth: "Modrinth",
  curseforge: "CurseForge",
};
