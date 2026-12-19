// 后端交给界面的原因：种类加参数，不带写好的句子；当前语言的说法在 copy/backend-reasons.ts，由 state 层换成字符串再交给组件。
// 参数里的 error、text 是系统、解析库或后端的原文，不翻译；path、dir 等是给人看的路径。

/** 一个路径或路径段为什么不能拼进目标目录。 */
export type UnsafePathDto = "empty" | "absolute" | "backslash" | "colon" | "empty_segment" | "dot_segment" | "trailing_dot_or_space" | "separator";

/** JSON 哪里读不懂：value 是取值的类型或形状不对，syntax 是写法不合法或没写完。 */
export interface JsonProblemDto {
  fault: "value" | "syntax";
  line: number;
  column: number;
}

/** 其他启动器的一项设置读到了却不迁移的原因。 */
export type IgnoredReasonDto =
  | { kind: "no_counterpart" }
  /** 启动前后命令与环境变量：只由玩家本人在实例设置里填写，不从其他启动器带进来。 */
  | { kind: "enter_manually" }
  | { kind: "max_memory_only" }
  | { kind: "maximized_window" }
  | { kind: "custom_running_dir" }
  | { kind: "invalid_value" }
  | { kind: "pcl_java_elsewhere" }
  | { kind: "hmcl_unknown_value"; value: string }
  | { kind: "hmcl_java_by_version" }
  | { kind: "hmcl_java_path_unsaved" }
  | { kind: "zero_memory" }
  | { kind: "java_not_absolute"; path: string }
  | { kind: "java_not_found"; path: string }
  | { kind: "java_not_in_folder"; path: string }
  | { kind: "not_java"; path: string }
  | { kind: "window_out_of_range"; width: number; height: number };

/** 来源里有、不导入的一个组件：component 是组件本身不导入，customized 是只有对它的自定义修改不导入。 */
export type UnsupportedComponentDto = { kind: "component"; name: string } | { kind: "customized"; name: string };

/** 其他启动器的文件读不懂的原因。 */
export type ForeignInvalidReasonDto =
  | { kind: "not_utf8" }
  | ({ kind: "json" } & JsonProblemDto)
  | { kind: "not_object" }
  | { kind: "out_of_range"; key: string }
  | { kind: "not_integer"; key: string }
  | { kind: "not_true_false"; key: string }
  | { kind: "value_not_json"; key: string; error: string }
  | { kind: "no_java_path"; key: string }
  | { kind: "wrong_type"; key: string; expected: "bool" | "number" | "string" | "string_or_number" | "string_array" }
  | { kind: "pack_format" }
  | { kind: "no_minecraft" }
  | { kind: "no_component_version"; uid: string }
  | { kind: "unsafe_component_version"; uid: string; version: string; problem: UnsafePathDto }
  | { kind: "unsafe_game_version"; version: string; problem: UnsafePathDto }
  | { kind: "no_loader_name" }
  | { kind: "no_loader_version"; loader: string }
  | { kind: "unsafe_loader_version"; loader: string; version: string; problem: UnsafePathDto }
  | { kind: "db_unopened"; error: string }
  | { kind: "db_locked"; error: string }
  | { kind: "db_unreadable"; error: string }
  | { kind: "db_unknown" }
  | { kind: "unsafe_folder_name"; name: string }
  | { kind: "no_instance_game_version" }
  | { kind: "no_instance_loader_version" }
  | { kind: "unsafe_instance_loader_version"; version: string; problem: UnsafePathDto }
  | ({ kind: "launch_settings" } & JsonProblemDto);

/** 其他启动器的实例导入不了、或文件夹里认不出实例的原因。 */
export type ForeignUnsupportedReasonDto =
  | { kind: "unrecognized" }
  | { kind: "not_absolute" }
  | { kind: "modrinth_by_folder" }
  | { kind: "official_by_folder" }
  | { kind: "no_game_version" }
  | { kind: "curseforge_loader"; name: string }
  | { kind: "modrinth_loader"; name: string }
  | { kind: "prism_loader"; name: string }
  | { kind: "instance_type" }
  | { kind: "several_loaders"; names: string[] }
  | { kind: "not_in_modrinth" }
  | { kind: "profile_not_found" }
  | { kind: "not_installed" }
  | { kind: "no_instance_folder" }
  | { kind: "version_file_name"; name: string }
  | { kind: "game_directory" }
  | { kind: "current_game_directory" }
  | { kind: "added_game_directory" };

/**
 * 一次失败的原因：io 是读写文件失败，json、instance_settings、play_records、crash_report 是启动器自己的文件读不懂，
 * record_format 是游玩记录或崩溃报告的格式版本不认识（found 是文件里的，supported 是能读的），other 是其余错误连同原因链的原文，
 * 只有简体中文界面照写，别的语言请用户看启动器日志。
 */
export type FailureReasonDto =
  | { kind: "io"; path: string; error: string }
  | { kind: "json"; path: string; error: string }
  | { kind: "instance_settings"; path: string; error: string }
  | { kind: "play_records"; path: string; error: string }
  | { kind: "crash_report"; path: string; error: string }
  | { kind: "record_format"; path: string; record: "play_records" | "crash_report"; found: number; supported: number[] }
  | { kind: "foreign_invalid"; path: string; reason: ForeignInvalidReasonDto }
  | { kind: "foreign_unsupported"; dir: string; reason: ForeignUnsupportedReasonDto }
  | { kind: "other"; text: string };

/**
 * 实例移好了、有一项没跟过去的原因。original 是留在原位置的备份目录，staged 是暂存里的备份目录，target 是目标里它的备份目录；
 * source_reused 的 path 是原游戏目录里那个同名的新实例。
 */
export type MoveFollowUpReasonDto =
  | { kind: "failed"; cause: FailureReasonDto }
  | { kind: "source_reused"; path: string }
  | { kind: "backups_not_merged"; original: string; cause: FailureReasonDto | null }
  | { kind: "staged_backups_not_merged"; staged: string; original: string; cause: FailureReasonDto | null }
  | { kind: "backups_not_copied"; original: string }
  | { kind: "backups_missing"; target: string; original: string }
  | { kind: "backups_unreachable"; cause: FailureReasonDto; original: string }
  | { kind: "backups_unflushed"; cause: FailureReasonDto }
  | { kind: "instance_unflushed"; cause: FailureReasonDto }
  | { kind: "instance_missing" }
  | { kind: "instance_unreachable"; cause: FailureReasonDto }
  | { kind: "staged_maybe_only" }
  | { kind: "staged_undecided"; cause: FailureReasonDto }
  | { kind: "not_from_move" };

/** 一个 JSON 值是哪一种。 */
export type JsonKindDto = "null" | "bool" | "number" | "string" | "array" | "object";

/** 记数据格式的文件读不懂的原因；out_of_range 的 found 是文件里那个数字的写法。 */
export type StampProblemDto =
  | { kind: "read_failed"; error: string }
  | { kind: "not_json"; error: string }
  | { kind: "not_object"; found: JsonKindDto }
  | { kind: "no_number" }
  | { kind: "not_integer"; found: JsonKindDto }
  | { kind: "out_of_range"; found: string };

/**
 * 一条变更历史不可回滚的原因：reverted 已回滚过；superseded 的 file_name 之后又更新过；backup_missing 的 backup 是不在了的备份
 * 文件名；install、remove、rollback 是事件本身不支持回滚。
 */
export type RollbackBlockDto =
  | { kind: "reverted" }
  | { kind: "superseded"; file_name: string }
  | { kind: "backup_missing"; backup: string }
  | { kind: "install" }
  | { kind: "remove" }
  | { kind: "rollback" };

/**
 * 启动时文件没备齐（files_failed、files_offline 的 reason）、进程起不来（spawn_failed 的 message）的原因。message 是后端的中文原文，
 * 只有简体中文界面用它。java_list 是取不到 Java 的下载清单，java_unusable 是刚下载的 Java 跑不起来，authlib_info 是读不懂
 * authlib-injector 的构建信息，other 只有原文。
 */
export type LaunchCauseDto = { message: string } & (
  | { kind: "client_jar_missing" }
  | { kind: "request"; url: string }
  | { kind: "status"; url: string; status: number }
  | { kind: "incomplete"; url: string; expected: number; actual: number }
  | { kind: "size_mismatch"; url: string; expected: number; actual: number }
  | { kind: "checksum"; algorithm: string; expected: string; actual: string }
  | { kind: "io"; path: string }
  | { kind: "archive"; path: string }
  | { kind: "unsafe_path"; path: string }
  | { kind: "java_list"; major: number }
  | { kind: "java_unusable"; major: number }
  | { kind: "authlib_info"; url: string }
  | { kind: "authlib_checksum" }
  | { kind: "spawn"; program: string; error: string }
  | { kind: "other" }
);

/** 发布签名整合包进到了哪一步。 */
export type PublishStageDto =
  | { kind: "hash"; count: number }
  | { kind: "query_modrinth"; count: number }
  | { kind: "query_curseforge"; count: number }
  | { kind: "write"; count: number }
  | { kind: "verify" }
  | { kind: "published"; path: string };
