// 后端给的原因与发布进度的说法。后端只给种类与参数，简体中文的这些句子与后端 Display 写进日志、报错原文的逐字相同，改一处要改另一处；
// ROLLBACK_BLOCK_COPY 与 MIGRATION_LOOKUP_COPY 后端没有对应的句子，只写在这里。

import { APP_NAME } from "../lib/app-info";

/** 路径或路径段不能用的原因，填在「……无效：」后面。 */
export const UNSAFE_PATH_COPY = {
  empty: "路径为空",
  absolute: "是绝对路径",
  backslash: "含反斜杠",
  colon: "含冒号（盘符或备用数据流）",
  empty_segment: "含空段",
  dot_segment: "含 . 或 .. 段",
  trailing_dot_or_space: "有段以点或空格结尾",
  separator: "含路径分隔符",
};

export const JSON_PROBLEM_COPY = {
  value: ({ line, column }: { line: number; column: number }) => `第 ${line} 行第 ${column} 列的取值无效`,
  syntax: ({ line, column }: { line: number; column: number }) => `JSON 格式无效（第 ${line} 行第 ${column} 列）`,
};

/** 一项设置应是什么类型，填在「……应为」后面。 */
export const EXPECTED_TYPE_COPY = {
  bool: "布尔值",
  number: "数字",
  string: "字符串",
  string_or_number: "字符串或数字",
  string_array: "字符串数组",
};

export const IGNORED_REASON_COPY = {
  no_counterpart: `${APP_NAME}没有对应的设置项`,
  enter_manually: "不自动导入，可在实例设置中自行填写",
  max_memory_only: `${APP_NAME}只设置最大内存`,
  maximized_window: `${APP_NAME}不支持以最大化窗口启动`,
  custom_running_dir: `${APP_NAME}不支持自定义运行目录`,
  invalid_value: "取值无效",
  pcl_java_elsewhere: `PCL 将此项保存在其他文件中，${APP_NAME}无法读取`,
  hmcl_unknown_value: ({ value }: { value: string }) => `无法识别 HMCL 中的取值 ${value}`,
  hmcl_java_by_version: `HMCL 按版本号选择 Java，${APP_NAME}没有对应的设置项`,
  hmcl_java_path_unsaved: "HMCL 未保存所选 Java 的路径",
  zero_memory: "最大内存为 0 MB",
  java_not_absolute: ({ path }: { path: string }) => `Java 路径不是绝对路径：${path}`,
  java_not_found: ({ path }: { path: string }) => `未找到 ${path}`,
  java_not_in_folder: ({ path }: { path: string }) => `${path} 中未找到 Java`,
  not_java: ({ path }: { path: string }) => `${path} 不是 Java 可执行文件`,
  window_out_of_range: ({ width, height }: { width: number; height: number }) => `窗口大小 ${width} × ${height} 超出${APP_NAME}允许的范围`,
};

export const UNSUPPORTED_COMPONENT_COPY = {
  component: ({ name }: { name: string }) => name,
  customized: ({ name }: { name: string }) => `${name} 的自定义修改`,
};

export const FOREIGN_INVALID_COPY = {
  not_utf8: "文件不是 UTF-8 编码的文本",
  json: ({ problem }: { problem: string }) => problem,
  not_object: "内容不是 JSON 对象",
  out_of_range: ({ key }: { key: string }) => `${key} 的值超出范围`,
  not_integer: ({ key }: { key: string }) => `${key} 的值不是整数`,
  not_true_false: ({ key }: { key: string }) => `${key} 的值不是 True 或 False`,
  value_not_json: ({ key, error }: { key: string; error: string }) => `${key} 不是有效的 JSON：${error}`,
  no_java_path: ({ key }: { key: string }) => `${key} 中没有 Java 路径`,
  wrong_type: ({ key, expected }: { key: string; expected: string }) => `${key} 应为${expected}`,
  pack_format: "只支持格式版本 1",
  no_minecraft: "缺少 Minecraft 组件",
  no_component_version: ({ uid }: { uid: string }) => `缺少 ${uid} 的版本号`,
  unsafe_component_version: ({ uid, version, problem }: { uid: string; version: string; problem: string }) => `${uid} 的版本号「${version}」无效：${problem}`,
  unsafe_game_version: ({ version, problem }: { version: string; problem: string }) => `游戏版本号「${version}」无效：${problem}`,
  no_loader_name: "baseModLoader.name 为空",
  no_loader_version: ({ loader }: { loader: string }) => `加载器 ${loader} 缺少版本号`,
  unsafe_loader_version: ({ loader, version, problem }: { loader: string; version: string; problem: string }) => `加载器 ${loader} 的版本号「${version}」无效：${problem}`,
  db_unopened: ({ error }: { error: string }) => `无法以只读方式打开（${error}）。请关闭 Modrinth App 后重试`,
  db_locked: ({ error }: { error: string }) => `无法读取实例库（${error}）。请关闭 Modrinth App 后重试`,
  db_unreadable: ({ error }: { error: string }) => `无法读取实例库（${error}）`,
  db_unknown: "无法识别 Modrinth App 的数据格式",
  unsafe_folder_name: ({ name }: { name: string }) => `实例文件夹名无效：${name}`,
  no_instance_game_version: "实例缺少游戏版本",
  no_instance_loader_version: "实例缺少加载器版本",
  unsafe_instance_loader_version: ({ version, problem }: { version: string; problem: string }) => `加载器版本号「${version}」无效：${problem}`,
  launch_settings: ({ problem }: { problem: string }) => `实例的启动设置无效（${problem}）`,
};

export const FOREIGN_UNSUPPORTED_COPY = {
  unrecognized: "未识别出其他启动器的实例",
  not_absolute: "路径不是绝对路径",
  modrinth_by_folder: "Modrinth App 的实例须按设置目录与实例文件夹名读取",
  official_by_folder: "官方启动器的安装配置须按配置文件与配置名读取",
  no_game_version: "缺少游戏版本",
  curseforge_loader: ({ name }: { name: string }) => `不支持加载器 ${name}`,
  modrinth_loader: ({ name }: { name: string }) => `不支持的加载器：${name}`,
  prism_loader: ({ name }: { name: string }) => `不支持加载器 ${name}`,
  instance_type: "不支持此类实例",
  several_loaders: ({ names }: { names: readonly string[] }) => `实例同时使用了多个加载器：${names.join("、")}`,
  not_in_modrinth: "Modrinth App 中未找到此实例",
  profile_not_found: "官方启动器中未找到此安装配置",
  not_installed: "Modrinth App 中尚未安装完成",
  no_instance_folder: "实例文件夹不存在",
  version_file_name: ({ name }: { name: string }) => `实例文件夹中的 ${name} 与新实例的版本文件同名。请使用其他实例名称`,
  game_directory: "此文件夹是其他启动器的游戏目录。请在「游戏目录」中切换到或添加此文件夹，其中的版本将直接作为实例显示",
  current_game_directory: `此文件夹已是${APP_NAME}的当前游戏目录，其中的版本已显示在实例库中`,
  added_game_directory: `此文件夹已是${APP_NAME}的游戏目录。请在「游戏目录」中切换到此文件夹，其中的版本将直接作为实例显示`,
};

/** 读取、导入其他启动器的实例报错时的整句。简体中文界面直接用后端原文（与这里逐字相同），这两条是译表的底本。 */
export const FOREIGN_ERROR_COPY = {
  invalid: (path: string, reason: string) => `无法解析 ${path}：${reason}`,
  unsupported: (dir: string, reason: string) => `无法导入 ${dir}：${reason}`,
};

/** 一次失败的原因。error 是系统或解析库的原文。 */
export const FAILURE_COPY = {
  io: ({ path, error }: { path: string; error: string }) => `文件 IO 失败: ${path}：${error}`,
  json: ({ path, error }: { path: string; error: string }) => `无法解析 ${path}：${error}`,
  instance_settings: ({ path, error }: { path: string; error: string }) => `解析 版本设置 失败: ${path}：${error}`,
  play_records: ({ path, error }: { path: string; error: string }) => `解析 游玩记录 失败: ${path}：${error}`,
  crash_report: ({ path, error }: { path: string; error: string }) => `解析 崩溃报告 失败: ${path}：${error}`,
  record_format: ({ path, record, found, supported }: { path: string; record: "play_records" | "crash_report"; found: number; supported: readonly number[] }) =>
    record === "play_records"
      ? `解析 游玩记录 失败: ${path}：格式版本是 ${found}，当前只能识别 ${supported.join(" 与 ")}`
      : `解析 崩溃报告 失败: ${path}：格式版本为 ${found}，当前只支持 [${supported.join(", ")}]`,
  foreign_invalid: ({ path, reason }: { path: string; reason: string }) => `无法解析 ${path}：${reason}`,
  foreign_unsupported: ({ dir, reason }: { dir: string; reason: string }) => `无法导入 ${dir}：${reason}`,
  other: ({ text }: { text: string }) => text,
};

/** 实例移好了、有一项没跟过去的原因。cause 是写好的失败原因，没有时为 null。 */
export const MOVE_FOLLOW_UP_COPY = {
  failed: ({ cause }: { cause: string }) => cause,
  source_reused: ({ path }: { path: string }) => `原游戏目录中已存在同名的新实例（${path}）。该名称下的游玩记录无法区分归属，已保留在原游戏目录`,
  backups_not_merged: ({ original, cause }: { original: string; cause: string | null }) => `原备份未全部合并到目标，仍保留在 ${original}${cause === null ? "" : `：${cause}`}`,
  staged_backups_not_merged: ({ staged, original, cause }: { staged: string; original: string; cause: string | null }) =>
    `暂存中仍有未合并到目标的备份（${staged}），原备份保留在 ${original}${cause === null ? "" : `：${cause}`}`,
  backups_not_copied: ({ original }: { original: string }) => `原备份未复制副本，保留在 ${original}`,
  backups_missing: ({ target, original }: { target: string; original: string }) => `目标中没有此备份（${target}），原备份保留在 ${original}`,
  backups_unreachable: ({ cause, original }: { cause: string; original: string }) => `无法访问目标中的备份（${cause}），原备份保留在 ${original}`,
  backups_unflushed: ({ cause }: { cause: string }) => `目标中的备份未能写入磁盘，原备份将保留到下次启动时删除：${cause}`,
  instance_unflushed: ({ cause }: { cause: string }) => `目标中的实例未能写入磁盘，原件将保留到下次启动时删除：${cause}`,
  instance_missing: "目标中没有此实例，已保留原件",
  instance_unreachable: ({ cause }: { cause: string }) => `无法访问目标中的实例（${cause}），已保留原件`,
  staged_maybe_only: "目标中没有此实例，暂存中的副本可能是唯一的一份，未删除",
  staged_undecided: ({ cause }: { cause: string }) => `无法访问目标中的实例（${cause}），未删除暂存中的副本`,
  not_from_move: "不是本次移动放入的内容，未删除",
};

/** 一个 JSON 值是哪一种，填进记数据格式的文件读不懂的原因里。 */
export const JSON_KIND_COPY = {
  null: "null",
  bool: "布尔值",
  number: "数字",
  string: "字符串",
  array: "数组",
  object: "对象",
};

/** 记数据格式的文件读不懂的原因，填在句子的括号里。 */
export const STAMP_PROBLEM_COPY = {
  read_failed: ({ error }: { error: string }) => `读文件出错：${error}`,
  not_json: ({ error }: { error: string }) => `不是 JSON：${error}`,
  not_object: ({ found }: { found: string }) => `不是 JSON 对象，而是${found}`,
  no_number: "缺 data_format",
  not_integer: ({ found }: { found: string }) => `data_format 是${found}，不是整数`,
  out_of_range: ({ found }: { found: string }) => `data_format 不是 1 到 4294967295 之间的整数：${found}`,
};

/** 一条变更历史不可回滚的原因，显示在变更历史的那一条上与通知正文里。 */
export const ROLLBACK_BLOCK_COPY = {
  reverted: "该更新已回滚",
  superseded: ({ file_name }: { file_name: string }) => `${file_name} 之后又更新过，请先回滚之后的那次更新`,
  backup_missing: ({ backup }: { backup: string }) => `备份文件 ${backup} 已不在 mods 目录里`,
  install: "安装事件不支持回滚，请直接移除对应文件",
  remove: "移除事件不支持回滚",
  rollback: "回滚事件本身不可再回滚",
};

/** 升级预检里一个 Mod 没查出结果的原因，显示在那一行的第二行。查询报错的用错误自己的正文，不在这里。 */
export const MIGRATION_LOOKUP_COPY = {
  truncated: "平台上的版本过多，未能全部读取",
};

/** 发布签名整合包的进度，显示在发布弹窗的进度条旁。 */
export const PUBLISH_STAGE_COPY = {
  hash: ({ count }: { count: number }) => `读取并计算 ${count} 个文件的哈希`,
  query_modrinth: ({ count }: { count: number }) => `向 Modrinth 查询 ${count} 个 Mod`,
  query_curseforge: ({ count }: { count: number }) => `向 CurseForge 查询 ${count} 个文件`,
  write: ({ count }: { count: number }) => `写出清单与 ${count} 个新增自托管文件`,
  verify: "签名并自校验清单",
  published: ({ path }: { path: string }) => `已发布到 ${path}`,
};
