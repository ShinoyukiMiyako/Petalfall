// 复制实例弹窗文案的英文译表。

import { formatBytes } from "../../domain/format";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./clone-copy.zh-CN";

export const CLONE_COPY = {
  title: "Duplicate instance",
  subtitle: (name) => `Create a copy of “${name}” in the current game directory`,
  nameLabel: "New instance name",
  defaultName: (name) => `${name} copy`,
  checking: "Checking the instance files…",
  previewError: (reason) => `Couldn't check the instance files: ${reason}`,
  retry: "Retry",
  size: "To be copied",
  sizeValue: (bytes, files) => `${formatBytes(bytes)} · ${files === 1 ? "1 file" : `${files} files`}`,
  free: "Available space",
  notIsolated: "Version isolation is off for this instance, so the copy will share mods and worlds with the original.",
  excluded: "Play records, world backups, and launch logs won't be copied.",
  blockedTitle: "Can't duplicate right now",
  linkPaths: (paths) => `Affected paths: ${paths.join(", ")}`,
  cancel: "Cancel",
  confirm: "Duplicate",
  checkingReason: "Checking the instance files",
  previewFailedReason: "The instance file check failed. Retry it before duplicating",
} satisfies Copy<typeof zh.CLONE_COPY>;
