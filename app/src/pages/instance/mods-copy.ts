// 实例详情页 Mod 与设置两个标签页的文案：按界面语言选表。平台名是专名，通道叫法取自公共词，都不进三份表。

import { RELEASE_CHANNEL_LABEL } from "../../copy/common";
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./mods-copy.en-US";
import * as zhCN from "./mods-copy.zh-CN";
import * as zhTW from "./mods-copy.zh-TW";

export const { MODS_COPY, DEPS_COPY, UPDATE_PREVIEW_COPY, SWITCH_VERSION_COPY, SETTINGS_COPY, ISOLATION_POLICY_LABEL, JVM_PRESET_LABEL } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const SOURCE_LABEL = { modrinth: "Modrinth", curseforge: "CurseForge" } as const;

/** Mod 版本的不稳定通道沿用启动器自己发布通道的叫法；正式版不标。 */
export const MOD_CHANNEL_LABEL = { beta: RELEASE_CHANNEL_LABEL.beta, alpha: RELEASE_CHANNEL_LABEL.preview } as const;
