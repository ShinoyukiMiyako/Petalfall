// 把后端出参里种类加参数的原因写成当前语言的字符串，再交给组件、通知与任务日志：字段名不变，类型只剩字符串。

import { moveFollowUpReasonText, rollbackBlockText, stampProblemText } from "../copy/backend-reasons";
import type { MoveFollowUpReasonDto, RollbackBlockDto, StampProblemDto } from "../ipc/backend-reasons";
import type { RollbackCheck } from "../ipc/history";
import type { DataFormatUnreadableDto, MoveBlockerDto, MoveFollowUpDto, MovePreviewDto } from "../ipc/instances";

/** 记数据格式的文件读不懂的原因。任务日志里读回来的已经是写好的句子，原样给出。 */
export function wordedDataFormat(detail: DataFormatUnreadableDto<string | StampProblemDto>): DataFormatUnreadableDto {
  const { path, reason } = detail;
  return { path, reason: typeof reason === "string" ? reason : stampProblemText(reason) };
}

/** 移动的一个拦截项。 */
export function wordedMoveBlocker(blocker: MoveBlockerDto<string | StampProblemDto>): MoveBlockerDto {
  return blocker.kind === "data_format_unreadable" ? { kind: blocker.kind, ...wordedDataFormat(blocker) } : blocker;
}

/** 移动前的预检。 */
export function wordedMovePreview(preview: MovePreviewDto<StampProblemDto>): MovePreviewDto {
  return { ...preview, blockers: preview.blockers.map(wordedMoveBlocker) };
}

/** 一条变更历史能否回滚。 */
export function wordedRollbackCheck(check: RollbackCheck<RollbackBlockDto>): RollbackCheck {
  return { ...check, reason: check.reason === null ? null : rollbackBlockText(check.reason) };
}

/** 移动完成后要提示的一项。 */
export function wordedMoveFollowUp(item: MoveFollowUpDto<MoveFollowUpReasonDto>): MoveFollowUpDto {
  return { ...item, reason: moveFollowUpReasonText(item.reason) };
}
