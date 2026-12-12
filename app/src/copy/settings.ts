// 全局设置项的选项：按界面语言选表，取值与语言的自称只写这一份。设置页与首次启动向导共用同一套，两处说法始终一致。

import { ACCENT_NAMES, APPEARANCE_MODES, type AccentName, type AppearanceMode } from "../domain/types";
import type { UiLanguage } from "../ipc/config";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./settings.en-US";
import * as zhCN from "./settings.zh-CN";
import * as zhTW from "./settings.zh-TW";

const copy = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { JAVA_SOURCE_LABEL, INTERFACE_COPY } = copy;

export const MODE_OPTIONS: readonly { value: AppearanceMode; label: string; desc: string }[] = APPEARANCE_MODES.map((value) => ({ value, ...copy.MODE_TEXT[value] }));

export const ACCENT_OPTIONS: readonly { value: AccentName; label: string }[] = ACCENT_NAMES.map((value) => ({ value, label: copy.ACCENT_LABEL[value] }));

/**
 * 界面语言的选项。名称与说明用那门语言自己的话，不随界面语言换：换过去的人才看得懂，所以不进三份表。
 * 下拉里给哪些由 domain/ui-language 的 OFFERED_LANGUAGES 定。
 */
export const LANGUAGE_OPTIONS: readonly { value: UiLanguage; label: string; desc: string }[] = [
  { value: "zh-CN", label: "简体中文", desc: "界面、Toast 与崩溃诊断的文案语言" },
  { value: "en-US", label: "English", desc: "The language of the interface, notifications and crash diagnosis" },
  { value: "zh-TW", label: "繁體中文", desc: "介面、通知與崩潰診斷所使用的語言" },
];
