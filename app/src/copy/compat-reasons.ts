// 落位判定对不上或拿不准的原因：发现页安装目标的每一行都可能显示。后端给的是种类与参数，句子在这里按界面语言写。

import type { CompatReasonDto, ModLoader } from "../ipc/mods";
import { selectCopy } from "../lib/i18n";
import { EXTRA_LOADER_NAME, LOADER_NAME } from "./common";
import * as enUS from "./compat-reasons.en-US";
import * as zhCN from "./compat-reasons.zh-CN";
import * as zhTW from "./compat-reasons.zh-TW";

const { COMPAT_REASON_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

const loaderName = (loader: ModLoader): string => (loader === "liteloader" ? EXTRA_LOADER_NAME.liteloader : LOADER_NAME[loader]);

export function compatReasonText(reason: CompatReasonDto): string {
  switch (reason.kind) {
    case "no_mod_loader":
      return COMPAT_REASON_COPY.noModLoader;
    case "loader_mismatch":
      return COMPAT_REASON_COPY.loaderMismatch(reason.needed.map(loaderName), reason.installed.map(loaderName));
    case "game_version_mismatch":
      return COMPAT_REASON_COPY.gameVersionMismatch(reason.mc_version);
    case "no_versions":
      return COMPAT_REASON_COPY.noVersions;
    case "loaders_unlisted":
      return COMPAT_REASON_COPY.loadersUnlisted;
    case "game_versions_unlisted":
      return COMPAT_REASON_COPY.gameVersionsUnlisted;
    case "instance_version_unknown":
      return COMPAT_REASON_COPY.instanceVersionUnknown;
  }
}
