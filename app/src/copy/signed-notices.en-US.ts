// 签名整合包启动前通知的英文译表，与 signed-notices.zh-CN.ts 同名同形。

import type { Copy } from "../lib/i18n";
import type * as zh from "./signed-notices.zh-CN";

export const SIGNED_NOTICE_COPY = {
  unreachable: (serial) => ({ title: "Couldn't connect to the modpack server", body: serial === null ? "Launched with the current version" : `Launched with release ${serial}, the last one synced` }),
  expired: { title: "The modpack manifest has expired", body: "The server owner hasn't re-signed it in a long time. This launch uses the current version" },
  retired: { title: "This modpack has been retired", body: "Updates are no longer synced. This launch uses the current version" },
  moved: { title: "The modpack has moved to a new address", body: "Confirm the new address before syncing updates again. This launch uses the current version" },
  signerRotated: (fingerprint) => ({ title: "The modpack's signer has changed", body: `New signer's fingerprint: ${fingerprint}` }),
  newGroups: { title: "The modpack has new optional groups", body: "Change which optional groups are selected on the modpack card" },
  unsubscribed: { title: "Unsubscribed", body: "Mods managed by the modpack were disabled. Existing files were kept" },
} satisfies Copy<typeof zh.SIGNED_NOTICE_COPY>;
