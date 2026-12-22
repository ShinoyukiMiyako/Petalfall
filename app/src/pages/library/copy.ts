// 实例库页面自己的文案：按界面语言选表。修复横幅的摘要与明细由 model.ts 按损坏实例取 REPAIR_BODY_COPY 里的各句拼出来。
// 跨页面共用的（加载器名、启动入口、删除确认、通知目录）从 copy/ 引用，这里不重复。

import { PAGE_LABEL } from "../../copy/common";
import { selectCopy } from "../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

const { LIBRARY_COPY: TEXT, REPAIR_BODY_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export { REPAIR_BODY_COPY };

/** 页名与侧栏导航同一个，取公共文案表按语言选好的那一份。 */
export const LIBRARY_COPY = { ...TEXT, title: PAGE_LABEL.library };
