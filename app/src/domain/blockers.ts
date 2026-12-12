// 复制与升级的预检：后端给的拦截原因是种类加参数，在这里按界面语言写成句子，页面拿到的 reason 就是一句话。

import { brokenReasonText, currentUnknownText } from "../copy/instance-state";
import type { CloneBlockerDto, CloneBlockerWire, ClonePreviewDto, ClonePreviewWire, NotReadyReasonDto, UpgradeBlockerDto, UpgradeBlockerWire, UpgradePreviewDto, UpgradePreviewWire } from "../ipc/clone-upgrade";
import { incompleteFromDto, incompleteText } from "./adapt";

/** 实例为什么要先修复：与实例列表上的损坏原因同一句。 */
function notReadyText(reason: NotReadyReasonDto): string {
  return reason.kind === "incomplete" ? incompleteText(incompleteFromDto(reason.incomplete)) : brokenReasonText(reason);
}

export function cloneBlockerFromWire(blocker: CloneBlockerWire): CloneBlockerDto {
  return blocker.kind === "not_ready" ? { kind: "not_ready", reason: notReadyText(blocker.reason) } : blocker;
}

export function upgradeBlockerFromWire(blocker: UpgradeBlockerWire): UpgradeBlockerDto {
  switch (blocker.kind) {
    case "not_ready":
      return { kind: "not_ready", reason: notReadyText(blocker.reason) };
    case "current_unknown":
      return { kind: "current_unknown", reason: currentUnknownText(blocker.reason) };
    default:
      return blocker;
  }
}

export function clonePreviewFromWire(preview: ClonePreviewWire): ClonePreviewDto {
  return { ...preview, blockers: preview.blockers.map(cloneBlockerFromWire) };
}

export function upgradePreviewFromWire(preview: UpgradePreviewWire): UpgradePreviewDto {
  return { ...preview, blockers: preview.blockers.map(upgradeBlockerFromWire), clone: clonePreviewFromWire(preview.clone) };
}
