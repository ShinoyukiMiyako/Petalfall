// 设置 → 插件分区的文案：可用性与横幅、已安装列表、插件详情（状态、权限、设置项）、安装预览、插件索引与开发者工具。
// 按界面语言选表；按状态、权限挑句子在 ./model。
// 分区的两个总开关与列表标题在 settings/copy 的 PLUGINS_COPY；安装警示、停用原因这类多处共用的在 copy/plugins。

import { selectCopy } from "../../../lib/i18n";
import * as enUS from "./copy.en-US";
import * as zhCN from "./copy.zh-CN";
import * as zhTW from "./copy.zh-TW";

export const { PLUGIN_SECTION_COPY, SOURCE_LABEL, PLUGIN_LIST_COPY, PERMISSION_COPY, PLUGIN_DETAIL_COPY, INSTALL_PREVIEW_COPY, INDEX_COPY, DEV_TOOLS_COPY } = selectCopy({
  "zh-CN": zhCN,
  "en-US": enUS,
  "zh-TW": zhTW,
});
