// 启动器更新的文案：外壳的更新面板与发现新版本的通知、设置页关于分区的更新卡共用。按界面语言选表，挑句子的逻辑只写这一份。

import type { RefusalReason, UpdateChannel, UpdateSourceFailureDto } from "../ipc/system";
import { selectCopy } from "../lib/i18n";
import { CONFIRM_COPY } from "./notices";
import * as enUS from "./updater.en-US";
import * as zhCN from "./updater.zh-CN";
import * as zhTW from "./updater.zh-TW";

export { RELEASE_CHANNEL_OF, updateChannelLabel } from "./common";

const { UPDATE_COPY: TEXT, SOURCE_OWN_REASON, URL_REJECTION, CHANNEL_CONFIRM, RESTART_CONFIRM, REFUSAL_REASON, UPDATE_FOUND_TOAST } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export { UPDATE_FOUND_TOAST };

/** 重启确认的正文与取消键，普通更新与切换同一套：打包、备份这类本地任务不能说成下载；与关窗确认同一口径，有下载时取消键才写「继续下载」。 */
const restartCost = (tasks: number, downloads: number) => ({
  body: downloads === tasks ? RESTART_CONFIRM.downloadsBody(tasks) : RESTART_CONFIRM.tasksBody(tasks),
  cancelLabel: downloads > 0 ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.cancel,
});

export const UPDATE_COPY = {
  ...TEXT,
  /**
   * 下载中、已下好时改通道的确认：后端要丢掉旧通道的结果和下好的包，这是唯一会白白损失东西的情形。
   * 丢掉的只是能重新下载的安装包，所以是普通色调；正在下载时取消键写「继续下载」，免得与取消下载混淆。
   * versionChannel 是那个包为切换包时它所属的通道：它比当前旧、又属于另一条线，只写版本号会被读成一次普通更新，
   * 所以写成「已下载的测试版 1.0.0-beta.5」；普通更新为 null，只写版本号。
   */
  channelConfirm: (channel: UpdateChannel, version: string, downloading: boolean, versionChannel: UpdateChannel | null) => ({
    title: CHANNEL_CONFIRM.title(channel),
    body: downloading ? CHANNEL_CONFIRM.cancelsDownload(channel, version, versionChannel) : CHANNEL_CONFIRM.discardsDownloaded(channel, version, versionChannel),
    confirmLabel: CHANNEL_CONFIRM.confirmLabel(channel),
    cancelLabel: downloading ? CONFIRM_COPY.keepDownloading : CONFIRM_COPY.cancel,
  }),
  restartConfirm: (tasks: number, downloads: number) => ({ title: RESTART_CONFIRM.title, confirmLabel: TEXT.restartInstall, ...restartCost(tasks, downloads) }),
  /** 切换包的重启确认。 */
  switchRestartConfirm: (target: UpdateChannel, tasks: number, downloads: number) => ({ title: RESTART_CONFIRM.switchTitle(target), confirmLabel: TEXT.restartSwitch, ...restartCost(tasks, downloads) }),
} as const;

/** 一个下载源失败的原因：落樱自己判定的按界面语言写，更新插件报的照写原文。 */
export function sourceFailureReason({ message, own_reason: own }: Pick<UpdateSourceFailureDto, "message" | "own_reason">): string {
  if (own === undefined) return message;
  switch (own.kind) {
    case "stalled":
      return SOURCE_OWN_REASON.stalled;
    case "over_hard_limit":
      return SOURCE_OWN_REASON.overHardLimit(own.limit);
    case "over_declared_size":
      return SOURCE_OWN_REASON.overDeclaredSize(own.limit);
    case "url_rejected":
      return SOURCE_OWN_REASON.urlRejected(own.url, URL_REJECTION[own.reason]);
  }
}

interface DownloadFailure {
  reason: string;
  signature: boolean;
  network: keyof typeof UPDATE_COPY.networkFailed | null;
  /** 试过的下载源个数，至少为 1。 */
  sourcesTried: number;
}

/**
 * 下载失败的写法，更新卡与更新面板共用。summary 是按原因写的说法；raw 是另放、可选中的后端原文，
 * 它多半是插件的英文，不拼进句子；试过多个源时它逐行写着各源的原文。签名不符时包已丢弃，原因是固定说法，没有要另放的。
 */
export function downloadFailureCopy({ reason, signature, network, sourcesTried }: DownloadFailure): { summary: string; raw: string | null } {
  if (signature) return { summary: UPDATE_COPY.downloadFailedBecause(UPDATE_COPY.signatureInvalid), raw: null };
  if (sourcesTried > 1) {
    const because = network === null ? UPDATE_COPY.sourcesFailed(sourcesTried) : UPDATE_COPY.allSourcesFailed[network];
    return { summary: UPDATE_COPY.downloadFailedBecause(because), raw: reason };
  }
  if (network !== null) return { summary: UPDATE_COPY.downloadFailedBecause(UPDATE_COPY.downloadNetworkFailed[network]), raw: reason };
  return { summary: UPDATE_COPY.downloadFailed, raw: reason };
}

/**
 * 下好、验过签却不能装，或切换目标被拒（有的根本没开始下）时的说明句，更新卡状态行的次句与更新面板的状态块共用。
 * 都不沿用「下载失败：……」的说法。后三种只随切换，target 取切换目标所属的那条线。
 */
export function downloadRefusalCopy(refusal: keyof typeof UPDATE_COPY.switchRefusal, target: UpdateChannel): string {
  const copy = UPDATE_COPY.switchRefusal;
  switch (refusal) {
    case "data_too_new":
      return copy.data_too_new;
    case "target_unsupported":
      return copy.target_unsupported(target);
    case "below_floor":
      return copy.below_floor(target);
    case "target_changed":
      return copy.target_changed(target);
  }
}

/** 下载中换过源时多说的一句；还在用第一个源（或后端还没报源）时为 null，界面不提源的事。 */
export function sourceSwitchedCopy(source: { index: number; count: number } | null): string | null {
  if (source === null || source.index === 0) return null;
  return UPDATE_COPY.sourceSwitched(source.index, source.count);
}

/** 本次会话被拒的一个版本：版本号、所属通道与原因，字段同 updater_info 的 refused 条目。 */
interface RefusedVersion {
  version: string;
  channel: UpdateChannel;
  reason: RefusalReason;
}

/**
 * 普通更新被拒的原因句，状态行的次句用它（刚下好就被拒时另接 UPDATE_COPY.discarded）。数据格式号不上界面，只写被拒的那一版。
 * target_unsupported 只随换通道出现，进不了普通更新的这句话，遇到是调用方取错了条目。
 */
export function refusalReasonCopy({ version, channel, reason }: RefusedVersion): string {
  switch (reason) {
    case "data_too_new":
      return REFUSAL_REASON.dataTooNew(version);
    case "preference_unsaved":
      return REFUSAL_REASON.preferenceUnsaved(channel, version);
    case "target_unsupported":
      throw new Error(`target_unsupported 只随换通道出现，普通更新的拒绝里不该有：${version}`);
  }
}

/** 一个可安装版本所属的通道，与偏好、包的通道放在一起，决定面板说明行与通知正文怎么写。 */
export interface UpdateChannels {
  /** 新版本所属的通道（UpdateDto 的 channel）。 */
  channel: UpdateChannel;
  /** 生效的偏好（updater_info 的 preference）。 */
  preference: UpdateChannel;
  /** 包的通道（updater_info 的 package_channel）。 */
  packageChannel: UpdateChannel;
}

/**
 * 更新面板里放在安装说明之前的通道说明行：新版本属于包的通道时没有这一行（与只有一条线时一样）；
 * 属于偏好通道时说装上就换过去了；属于别的线（偏好更快的人收到更慢的线上更新的版本）时说装上以后照常按偏好收更新。
 * discarded 为真（下好的包已丢弃、不会安装）时换成没有装上的说法，仍占原来那一行，正文不多出一行、也不跳。
 */
export function updateChannelNote({ channel, preference, packageChannel }: UpdateChannels, discarded: boolean): string | null {
  if (channel === packageChannel) return null;
  if (channel === preference) return discarded ? UPDATE_COPY.channelNoteSwitchesDiscarded(channel) : UPDATE_COPY.channelNoteSwitches(channel);
  return discarded ? UPDATE_COPY.channelNoteKeepsDiscarded(channel, preference) : UPDATE_COPY.channelNoteKeeps(channel, preference);
}

/** 发现新版本的通知正文：装上会换到偏好通道时用 switchesBody，其余不带正文，「查看」按钮自己说明去向。 */
export function updateFoundToastBody({ channel, preference, packageChannel }: UpdateChannels): string | undefined {
  return channel === preference && channel !== packageChannel ? UPDATE_FOUND_TOAST.switchesBody(channel) : undefined;
}
