// 第三方文字（整合包作者写的名称、版本号、文件名、路径）经过滤后在界面上的说法：按界面语言选表。过滤规则在 domain/third-party-text。

import { selectCopy } from "../lib/i18n";
import * as enUS from "./third-party.en-US";
import * as zhCN from "./third-party.zh-CN";
import * as zhTW from "./third-party.zh-TW";

export const THIRD_PARTY_COPY = {
  ...selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW }).THIRD_PARTY_COPY,
  /** 冒充性字样逐字换成它。后端也用这个字符遮字，所以不随界面语言变。 */
  mask: "＊",
  /** 自托管整合包的文字先经后端过滤，隐藏掉的整段换成简体的这一句，也不随界面语言变。 */
  hiddenByBackend: zhCN.THIRD_PARTY_COPY.hidden,
} as const;
