// 切换版本隔离弹窗与设置页「切换中」横幅文案的英文译表。

import type { Copy } from "../../lib/i18n";
import type * as zh from "./isolation-copy.zh-CN";

export const ISOLATION_SWITCH_COPY = {
  title: "Change version isolation",
  lead: "After the change, this instance will store its worlds and game settings in a different folder. Worlds in the current location won't be moved or deleted, but they'll no longer appear in this instance. Mods, resource packs, shader packs, and config files in the shared folder won't be copied.",
  from: "Current location",
  to: "New location",
  checking: "Reading worlds…",
  previewError: (reason) => `Couldn't read the worlds in the current location: ${reason}`,
  retry: "Retry",
  noMove: "This change doesn't affect where worlds are stored.",
  empty: "There are no worlds or settings to copy from the current location.",
  pickHint: "Selected worlds will be copied to the new location.",
  carrySettings: "Also copy game options (key binds, render distance, and more) and the server list",
  carrySettingsFiles: (files) => files.join(", "),
  cancel: "Cancel",
  switchOnly: "Change without copying",
  copyAndSwitch: "Copy and change",
  checkingReason: "Reading worlds",
  previewFailedReason: "Couldn't read the worlds in the current location. Retry before copying",
  emptyReason: "There's nothing to copy from the current location",
  nonePicked: "Select worlds or settings to copy",
  switching: "Copying worlds. Version isolation will change when it's done",
} satisfies Copy<typeof zh.ISOLATION_SWITCH_COPY>;
