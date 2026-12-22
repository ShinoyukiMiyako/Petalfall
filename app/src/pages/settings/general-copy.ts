// 设置页的文案：分区导航、读取、常规、下载、外观与关于。按界面语言选表；选项的取值与图标只写这一份。

import type { IconName } from "../../art/Icon";
import type { Settings } from "../../domain/adapt";
import type { UiScale } from "../../domain/types";
import { APP_NAME, APP_NAME_EN, APP_NAME_ZH_TW } from "../../lib/app-info";
import { activeLanguage, selectCopy } from "../../lib/i18n";
import type { SettingsSection } from "../../state/route";
import * as enUS from "./general-copy.en-US";
import * as zhCN from "./general-copy.zh-CN";
import * as zhTW from "./general-copy.zh-TW";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const {
  SETTINGS_TITLE,
  SETTINGS_NAV_LABEL,
  settingsSubtitle,
  UNSAVED_LABEL,
  gameSettingsSubtitle,
  saveFailed,
  aboutHint,
  aboutUpdateHint,
  aboutSwitchHint,
  UPDATE_DOT_LABEL,
  aboutNavLabel,
  LOAD_COPY,
  GENERAL_COPY,
  AUTO_BACKUP_SKIPPED_NOTE,
  DOWNLOAD_COPY,
  PROXY_COPY,
  PROXY_HOST_ERROR,
  PROXY_PORT_ERROR,
  APPEARANCE_COPY,
  COVER_STYLE_LABEL,
  ABOUT_COPY,
} = copy;

/** 「关于」的说明行由导航自己写（版本号、有没有更新），这里留空。 */
export const SECTION_META: Readonly<Record<SettingsSection, { icon: IconName; hint: string }>> = {
  general: { icon: "sliders", hint: copy.SECTION_HINT.general },
  download: { icon: "download", hint: copy.SECTION_HINT.download },
  java: { icon: "java", hint: copy.SECTION_HINT.java },
  game: { icon: "cpu", hint: copy.SECTION_HINT.game },
  storage: { icon: "drive", hint: copy.SECTION_HINT.storage },
  appearance: { icon: "palette", hint: copy.SECTION_HINT.appearance },
  plugins: { icon: "box", hint: copy.SECTION_HINT.plugins },
  about: { icon: "info", hint: "" },
};

const AFTER_LAUNCH_VALUES: readonly Settings["afterLaunch"][] = ["keep", "minimize", "close"];

export const AFTER_LAUNCH_OPTIONS = AFTER_LAUNCH_VALUES.map((value) => ({ value, ...copy.AFTER_LAUNCH[value] }));

const SOURCES: readonly { value: Settings["downloadSource"]; icon: IconName }[] = [
  { value: "auto", icon: "zap" },
  { value: "official_first", icon: "globe" },
  { value: "mirror_first", icon: "server" },
];

export const SOURCE_OPTIONS = SOURCES.map(({ value, icon }) => ({ value, icon, ...copy.SOURCE_TEXT[value] }));

/** 同时下载的文件数：8 到 256，步进 8。 */
export const CONCURRENCY = { min: 8, max: 256, step: 8, marks: [8, 64, 128, 256] } as const;

const PROXY_MODES: readonly Settings["proxyMode"][] = ["system", "none", "http", "socks5"];

export const PROXY_MODE_OPTIONS = PROXY_MODES.map((value) => ({ value, ...copy.PROXY_MODE[value] }));

/** 品牌卡上的产品名：大字是界面语言里的名字，后面一枚小字是另一个名字。英文界面只有一个名字。 */
const BRAND_NAMES: Readonly<Record<Settings["language"], { main: string; other: string | null }>> = {
  "zh-CN": { main: APP_NAME, other: APP_NAME_EN },
  "en-US": { main: APP_NAME_EN, other: null },
  "zh-TW": { main: APP_NAME_ZH_TW, other: APP_NAME_EN },
};

export const BRAND_NAME = BRAND_NAMES[activeLanguage()];

/** 界面缩放各档在分段控件上的标签。 */
export const UI_SCALE_LABEL: Readonly<Record<UiScale, string>> = {
  "100": "100%",
  "110": "110%",
  "125": "125%",
  "150": "150%",
};
