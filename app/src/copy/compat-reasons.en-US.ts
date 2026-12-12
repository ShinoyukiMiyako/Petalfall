// 落位判定对不上或拿不准的原因（英文）。出处与用途的说明见 compat-reasons.zh-CN.ts。

import type { Copy } from "../lib/i18n";
import type * as zh from "./compat-reasons.zh-CN";

const EITHER = new Intl.ListFormat("en-US", { type: "disjunction" });
const BOTH = new Intl.ListFormat("en-US", { type: "conjunction" });

export const COMPAT_REASON_COPY = {
  noModLoader: "This instance doesn't have a mod loader",
  loaderMismatch: (needed, installed) => `Requires ${EITHER.format(needed)}, but this instance uses ${BOTH.format(installed)}`,
  gameVersionMismatch: (mcVersion) => `Doesn't support Minecraft ${mcVersion}`,
  noVersions: "This project has no versions available",
  loadersUnlisted: "The platform doesn't list which loaders this version supports",
  gameVersionsUnlisted: "The platform doesn't list which Minecraft versions this version supports",
  instanceVersionUnknown: "Couldn't identify this instance's Minecraft version, so compatibility can't be confirmed",
} satisfies Copy<typeof zh.COMPAT_REASON_COPY>;
