// 后端给的原因（种类加参数）按当前语言写成句子：从其他启动器导入、实例移动的收尾、记数据格式的文件、变更历史不可回滚、
// 升级预检没查出结果、发布整合包的进度。
// 句子在按语言分的表里，以后端的种类为键；嵌在里面的原因先写成字符串，再作为参数填进外层那一句。

import type {
  FailureReasonDto,
  ForeignInvalidReasonDto,
  ForeignUnsupportedReasonDto,
  IgnoredReasonDto,
  JsonProblemDto,
  MoveFollowUpReasonDto,
  PublishStageDto,
  RollbackBlockDto,
  StampProblemDto,
  UnsupportedComponentDto,
} from "../ipc/backend-reasons";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./backend-reasons.en-US";
import * as zhCN from "./backend-reasons.zh-CN";
import * as zhTW from "./backend-reasons.zh-TW";

const COPY = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

/** 带种类的一条原因。 */
interface Kinded {
  readonly kind: string;
}

/** 每个种类一条：没有参数的是整句，有参数的是函数。 */
type Phrases<R extends Kinded> = { readonly [K in R["kind"]]: string | ((reason: Extract<R, { kind: K }>) => string) };

/** 按种类取句子填参数。前后端同包发布，表里没有的种类是契约破坏，抛出。 */
function phrase<R extends Kinded>(phrases: Phrases<R>, reason: R): string {
  const entry = phrases[reason.kind as R["kind"]] as string | ((reason: R) => string) | undefined;
  if (entry === undefined) throw new Error(`后端给的原因种类不认识：${JSON.stringify(reason)}`);
  return typeof entry === "string" ? entry : entry(reason);
}

const jsonProblem = (problem: JsonProblemDto): string => COPY.JSON_PROBLEM_COPY[problem.fault](problem);

/** 其他启动器的一项设置读到了却不迁移的原因。 */
export function ignoredReasonText(reason: IgnoredReasonDto): string {
  return phrase(COPY.IGNORED_REASON_COPY, reason);
}

/** 来源里有、不导入的一个组件的写法。 */
export function unsupportedComponentText(component: UnsupportedComponentDto): string {
  return phrase(COPY.UNSUPPORTED_COMPONENT_COPY, component);
}

function foreignInvalidText(reason: ForeignInvalidReasonDto): string {
  const copy = COPY.FOREIGN_INVALID_COPY;
  switch (reason.kind) {
    case "json":
    case "launch_settings":
      return copy[reason.kind]({ problem: jsonProblem(reason) });
    case "wrong_type":
      return copy.wrong_type({ key: reason.key, expected: COPY.EXPECTED_TYPE_COPY[reason.expected] });
    case "unsafe_component_version":
      return copy.unsafe_component_version({ ...reason, problem: COPY.UNSAFE_PATH_COPY[reason.problem] });
    case "unsafe_game_version":
      return copy.unsafe_game_version({ ...reason, problem: COPY.UNSAFE_PATH_COPY[reason.problem] });
    case "unsafe_loader_version":
      return copy.unsafe_loader_version({ ...reason, problem: COPY.UNSAFE_PATH_COPY[reason.problem] });
    case "unsafe_instance_loader_version":
      return copy.unsafe_instance_loader_version({ ...reason, problem: COPY.UNSAFE_PATH_COPY[reason.problem] });
    default:
      return phrase(copy, reason);
  }
}

function foreignUnsupportedText(reason: ForeignUnsupportedReasonDto): string {
  return phrase(COPY.FOREIGN_UNSUPPORTED_COPY, reason);
}

/** foreign_instance_invalid 的整句。 */
export function foreignInvalidErrorText(path: string, reason: ForeignInvalidReasonDto): string {
  return COPY.FOREIGN_ERROR_COPY.invalid(path, foreignInvalidText(reason));
}

/** foreign_instance_unsupported 的整句。 */
export function foreignUnsupportedErrorText(dir: string, reason: ForeignUnsupportedReasonDto): string {
  return COPY.FOREIGN_ERROR_COPY.unsupported(dir, foreignUnsupportedText(reason));
}

/** 一次失败的原因：句尾不带句号，可以接在冒号后面，也可以填进括号里。 */
export function failureReasonText(reason: FailureReasonDto): string {
  const copy = COPY.FAILURE_COPY;
  switch (reason.kind) {
    case "foreign_invalid":
      return copy.foreign_invalid({ path: reason.path, reason: foreignInvalidText(reason.reason) });
    case "foreign_unsupported":
      return copy.foreign_unsupported({ dir: reason.dir, reason: foreignUnsupportedText(reason.reason) });
    default:
      return phrase(copy, reason);
  }
}

/**
 * 从其他启动器导入的列表里，读不出的一行的原因。这一行的标题已经指认了实例，导入不了（foreign_unsupported）时
 * 只写原因那一段，不再重复「无法导入」与实例的完整路径；其余种类同 failureReasonText。
 */
export function foreignBrokenReasonText(reason: FailureReasonDto): string {
  return reason.kind === "foreign_unsupported" ? foreignUnsupportedText(reason.reason) : failureReasonText(reason);
}

/** 实例移好了、有一项没跟过去的原因。 */
export function moveFollowUpReasonText(reason: MoveFollowUpReasonDto): string {
  const copy = COPY.MOVE_FOLLOW_UP_COPY;
  const causeOf = (cause: FailureReasonDto | null) => (cause === null ? null : failureReasonText(cause));
  switch (reason.kind) {
    case "failed":
    case "backups_unflushed":
    case "instance_unflushed":
    case "instance_unreachable":
    case "staged_undecided":
      return copy[reason.kind]({ cause: failureReasonText(reason.cause) });
    case "backups_not_merged":
      return copy.backups_not_merged({ original: reason.original, cause: causeOf(reason.cause) });
    case "staged_backups_not_merged":
      return copy.staged_backups_not_merged({ staged: reason.staged, original: reason.original, cause: causeOf(reason.cause) });
    case "backups_unreachable":
      return copy.backups_unreachable({ original: reason.original, cause: failureReasonText(reason.cause) });
    default:
      return phrase(copy, reason);
  }
}

/** 记数据格式的文件读不懂的原因，填在句子的括号里。 */
export function stampProblemText(problem: StampProblemDto): string {
  const copy = COPY.STAMP_PROBLEM_COPY;
  switch (problem.kind) {
    case "not_object":
    case "not_integer":
      return copy[problem.kind]({ found: COPY.JSON_KIND_COPY[problem.found] });
    default:
      return phrase(copy, problem);
  }
}

/** 一条变更历史不可回滚的原因。 */
export function rollbackBlockText(reason: RollbackBlockDto): string {
  return phrase(COPY.ROLLBACK_BLOCK_COPY, reason);
}

/** 升级预检里，平台上的版本太多、读到的部分里没有适配目标的。 */
export function versionsTruncatedText(): string {
  return COPY.MIGRATION_LOOKUP_COPY.truncated;
}

/** 发布签名整合包进到了哪一步。 */
export function publishStageText(stage: PublishStageDto): string {
  return phrase(COPY.PUBLISH_STAGE_COPY, stage);
}
