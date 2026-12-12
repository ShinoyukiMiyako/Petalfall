// 首次启动向导的文案：按界面语言选表。登录方式的图标与排列不随语言变，只写这一份。

import type { IconName } from "../../art/Icon";
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

const table = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export const { WIZARD_LABEL, STEP_COPY, stepCounter, FOOTER_COPY, LANGUAGE_COPY, DIR_COPY, JAVA_STEP_COPY, ACCOUNT_STEP_COPY, DOWNLOAD_STEP_COPY, APPEARANCE_STEP_COPY } = table;

const { microsoft, offline, authlib } = table.LOGIN_OPTION_COPY;

/** 账户步的三种登录方式，按显示顺序；online 为真的要联网才能用。 */
export const LOGIN_OPTIONS: readonly { kind: "microsoft" | "offline" | "authlib"; name: string; desc: string; icon: IconName; online: boolean }[] = [
  { kind: "microsoft", ...microsoft, icon: "shield", online: true },
  { kind: "offline", ...offline, icon: "user", online: false },
  { kind: "authlib", ...authlib, icon: "server", online: true },
];
