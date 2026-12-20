// 游戏目录被更新的版本用过、或记数据格式的文件读不懂时的说法：命令报错的正文、移动的拦截项与任务失败原因共用。
// 句子在按语言分的表里，这里只按知不知道是哪一版用过来挑。

import type { DataFormatUnreadableDto, GameDirDataTooNewDto } from "../ipc/instances";
import type { UpdateChannel } from "../ipc/system";
import { selectCopy } from "../lib/i18n";
import { updateChannelLabel } from "./common";
import * as enUS from "./data-format.en-US";
import * as zhCN from "./data-format.zh-CN";
import * as zhTW from "./data-format.zh-TW";

const { DATA_FORMAT_COPY, DATA_FORMAT_TASK_FAILURE } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

export { DATA_FORMAT_TASK_FAILURE };

/** 用过这份数据的那一版：后端给的版本号与它所属的通道，两项同为空或同不为空。 */
export type DataWriter = Pick<GameDirDataTooNewDto, "written_by" | "written_by_channel">;

/** 后端没给出可信的版本时为 null；只给了版本或只给了通道是契约破坏，抛出。 */
function knownWriter({ written_by: version, written_by_channel: channel }: DataWriter): { version: string; channel: UpdateChannel } | null {
  if (version === null && channel === null) return null;
  if (version === null || channel === null) throw new Error(`written_by 与 written_by_channel 应同为空或同不为空，实为 ${JSON.stringify(version)}、${JSON.stringify(channel)}`);
  return { version, channel };
}

/** 知道是哪一版时的叫法；不知道时为 null。 */
function knownWriterName(writer: DataWriter): string | null {
  const known = knownWriter(writer);
  return known === null ? null : DATA_FORMAT_COPY.writer(updateChannelLabel(known.channel), known.version);
}

/** 用过这份数据的那一版的叫法：「预览版 1.1.0-dev.57」；不知道是哪一版时是「更新的落樱」。 */
export function dataWriterName(writer: DataWriter): string {
  const name = knownWriterName(writer);
  return name === null ? DATA_FORMAT_COPY.unknownWriter : name;
}

/** 该装的那一版：「预览版 1.1.0-dev.57 或更新的版本」；不知道是哪一版时是「更新的版本」。 */
export function newerVersionToInstall(writer: DataWriter): string {
  const name = knownWriterName(writer);
  return name === null ? DATA_FORMAT_COPY.later : DATA_FORMAT_COPY.orLater(name);
}

/** game_dir_data_too_new 的正文。 */
export function gameDirDataTooNewText(detail: GameDirDataTooNewDto): string {
  const name = knownWriterName(detail);
  return name === null ? DATA_FORMAT_COPY.tooNewUnknown(detail.path) : DATA_FORMAT_COPY.tooNew(detail.path, name);
}

/** data_format_unreadable 的正文。 */
export function dataFormatUnreadableText(detail: DataFormatUnreadableDto): string {
  return DATA_FORMAT_COPY.unreadable(detail.path, detail.reason);
}

/** 移动的拦截项 data_too_new：目标游戏目录被更新的版本用过。 */
export function moveTargetDataTooNewReason(writer: DataWriter): string {
  const name = knownWriterName(writer);
  return name === null ? DATA_FORMAT_COPY.moveTooNewUnknown : DATA_FORMAT_COPY.moveTooNew(name);
}

/** 移动的拦截项 data_format_unreadable：目标游戏目录里记数据格式的文件读不懂，reason 是后端给的原因原文。 */
export function moveTargetDataFormatUnreadableReason(reason: string): string {
  return DATA_FORMAT_COPY.moveUnreadable(reason);
}
