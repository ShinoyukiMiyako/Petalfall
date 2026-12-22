import { selectCopy } from "../../lib/i18n";
import * as enUS from "./manage-copy.en-US";
import * as zhCN from "./manage-copy.zh-CN";
import * as zhTW from "./manage-copy.zh-TW";

export const { MANAGE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });
