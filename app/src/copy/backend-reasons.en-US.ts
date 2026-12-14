// 后端给的原因与发布进度的英文译表。原因大多接在冒号后面或填进别的句子，句尾不加句号；填进括号里的几张表写成小写开头的短语。

import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./backend-reasons.zh-CN";

const files = (count: number) => (count === 1 ? "1 file" : `${count} files`);
const mods = (count: number) => (count === 1 ? "1 mod" : `${count} mods`);
const because = (cause: string | null) => (cause === null ? "" : `: ${cause}`);

export const UNSAFE_PATH_COPY = {
  empty: "empty",
  absolute: "an absolute path",
  backslash: "contains a backslash",
  colon: "contains a colon, as in a drive letter or an alternate data stream",
  empty_segment: "contains an empty segment",
  dot_segment: "contains a “.” or “..” segment",
  trailing_dot_or_space: "a segment ends with a period or a space",
  separator: "contains a path separator",
} satisfies Copy<typeof zh.UNSAFE_PATH_COPY>;

export const JSON_PROBLEM_COPY = {
  value: ({ line, column }) => `an invalid value at line ${line}, column ${column}`,
  syntax: ({ line, column }) => `invalid JSON at line ${line}, column ${column}`,
} satisfies Copy<typeof zh.JSON_PROBLEM_COPY>;

export const EXPECTED_TYPE_COPY = {
  bool: "a Boolean value",
  number: "a number",
  string: "a string",
  string_or_number: "a string or a number",
  string_array: "an array of strings",
} satisfies Copy<typeof zh.EXPECTED_TYPE_COPY>;

export const IGNORED_REASON_COPY = {
  no_counterpart: `${APP_NAME_EN} has no matching setting`,
  enter_manually: "Not imported automatically. You can enter it in the instance settings",
  max_memory_only: `${APP_NAME_EN} only sets the maximum memory`,
  maximized_window: `${APP_NAME_EN} can't start the game in a maximized window`,
  custom_running_dir: `${APP_NAME_EN} doesn't support a custom working directory`,
  invalid_value: "The value isn't valid",
  pcl_java_elsewhere: `PCL keeps this setting in another file, which ${APP_NAME_EN} can't read`,
  hmcl_unknown_value: ({ value }) => `The HMCL value ${value} isn't recognized`,
  hmcl_java_by_version: `HMCL picks Java by version number, and ${APP_NAME_EN} has no matching setting`,
  hmcl_java_path_unsaved: "HMCL didn't save the path of the selected Java",
  zero_memory: "The maximum memory is 0 MB",
  java_not_absolute: ({ path }) => `The Java path isn't an absolute path: ${path}`,
  java_not_found: ({ path }) => `${path} wasn't found`,
  java_not_in_folder: ({ path }) => `No Java was found in ${path}`,
  not_java: ({ path }) => `${path} isn't a Java executable`,
  window_out_of_range: ({ width, height }) => `The window size ${width} × ${height} is outside the range ${APP_NAME_EN} allows`,
} satisfies Copy<typeof zh.IGNORED_REASON_COPY>;

export const UNSUPPORTED_COMPONENT_COPY = {
  component: ({ name }) => name,
  customized: ({ name }) => `custom changes to ${name}`,
} satisfies Copy<typeof zh.UNSUPPORTED_COMPONENT_COPY>;

export const FOREIGN_INVALID_COPY = {
  not_utf8: "The file isn't UTF-8 text",
  json: ({ problem }) => `The file contains ${problem}`,
  not_object: "The content isn't a JSON object",
  out_of_range: ({ key }) => `The value of ${key} is out of range`,
  not_integer: ({ key }) => `The value of ${key} isn't an integer`,
  not_true_false: ({ key }) => `The value of ${key} isn't True or False`,
  value_not_json: ({ key, error }) => `${key} isn't valid JSON: ${error}`,
  no_java_path: ({ key }) => `${key} doesn't contain a Java path`,
  wrong_type: ({ key, expected }) => `${key} should be ${expected}`,
  pack_format: "Only format version 1 is supported",
  no_minecraft: "The Minecraft component is missing",
  no_component_version: ({ uid }) => `The version number of ${uid} is missing`,
  unsafe_component_version: ({ uid, version, problem }) => `The version number “${version}” of ${uid} isn't valid (${problem})`,
  unsafe_game_version: ({ version, problem }) => `The game version “${version}” isn't valid (${problem})`,
  no_loader_name: "baseModLoader.name is empty",
  no_loader_version: ({ loader }) => `The loader ${loader} has no version number`,
  unsafe_loader_version: ({ loader, version, problem }) => `The version number “${version}” of the loader ${loader} isn't valid (${problem})`,
  db_unopened: ({ error }) => `The file couldn't be opened in read-only mode (${error}). Close Modrinth App and try again`,
  db_locked: ({ error }) => `The instance library couldn't be read (${error}). Close Modrinth App and try again`,
  db_unreadable: ({ error }) => `The instance library couldn't be read (${error})`,
  db_unknown: "The data format of Modrinth App isn't recognized",
  unsafe_folder_name: ({ name }) => `The instance folder name isn't valid: ${name}`,
  no_instance_game_version: "The instance has no game version",
  no_instance_loader_version: "The instance has no loader version",
  unsafe_instance_loader_version: ({ version, problem }) => `The loader version “${version}” isn't valid (${problem})`,
  launch_settings: ({ problem }) => `The instance's launch settings contain ${problem}`,
} satisfies Copy<typeof zh.FOREIGN_INVALID_COPY>;

export const FOREIGN_UNSUPPORTED_COPY = {
  unrecognized: "No instance from another launcher was recognized",
  not_absolute: "The path isn't an absolute path",
  modrinth_by_folder: "Modrinth App instances have to be read by their settings folder and instance folder name",
  official_by_folder: "Minecraft Launcher installations have to be read by their profiles file and installation name",
  no_game_version: "The game version is missing",
  curseforge_loader: ({ name }) => `The loader ${name} isn't supported`,
  modrinth_loader: ({ name }) => `The loader ${name} isn't supported`,
  prism_loader: ({ name }) => `The loader ${name} isn't supported`,
  instance_type: "This type of instance isn't supported",
  several_loaders: ({ names }) => `The instance uses more than one loader: ${names.join(", ")}`,
  not_in_modrinth: "The instance wasn't found in Modrinth App",
  profile_not_found: "The installation wasn't found in the Minecraft Launcher",
  not_installed: "The instance hasn't finished installing in Modrinth App",
  no_instance_folder: "The instance folder doesn't exist",
  version_file_name: ({ name }) => `${name} in the instance folder has the same name as a version file of the new instance. Use a different instance name`,
  game_directory: "This folder is another launcher's game directory. Switch to it or add it in “Game directory”, and its versions will appear as instances",
  current_game_directory: `This folder is already ${APP_NAME_EN}'s current game directory, and its versions already appear in the Library`,
  added_game_directory: `This folder is already one of ${APP_NAME_EN}'s game directories. Switch to it in “Game directory”, and its versions will appear as instances`,
} satisfies Copy<typeof zh.FOREIGN_UNSUPPORTED_COPY>;

export const FOREIGN_ERROR_COPY = {
  invalid: (path, reason) => `Couldn't parse ${path}: ${reason}.`,
  unsupported: (dir, reason) => `Couldn't import ${dir}: ${reason}.`,
} satisfies Copy<typeof zh.FOREIGN_ERROR_COPY>;

export const FAILURE_COPY = {
  io: ({ path, error }) => `Couldn't read or write ${path}: ${error}`,
  json: ({ path, error }) => `Couldn't parse ${path}: ${error}`,
  instance_settings: ({ path, error }) => `Couldn't parse the version settings in ${path}: ${error}`,
  play_records: ({ path, error }) => `Couldn't parse the play history in ${path}: ${error}`,
  crash_report: ({ path, error }) => `Couldn't parse the crash report in ${path}: ${error}`,
  record_format: ({ path, record, found, supported }) =>
    `The ${record === "play_records" ? "play history" : "crash report"} in ${path} uses format version ${found}, but this version of ${APP_NAME_EN} only supports ${supported.join(" and ")}`,
  foreign_invalid: ({ path, reason }) => `Couldn't parse ${path}: ${reason}`,
  foreign_unsupported: ({ dir, reason }) => `Couldn't import ${dir}: ${reason}`,
  // text 是后端的原文，多是中文，不写出来
  other: () => `Reading or processing failed. See the ${APP_NAME_EN} log for details`,
} satisfies Copy<typeof zh.FAILURE_COPY>;

export const MOVE_FOLLOW_UP_COPY = {
  failed: ({ cause }) => cause,
  source_reused: ({ path }) =>
    `The original game directory already has a new instance with the same name (${path}). There's no way to tell which instance the play history under this name belongs to, so it was kept in the original game directory`,
  backups_not_merged: ({ original, cause }) => `Some of the original backups weren't merged into the target and are still in ${original}${because(cause)}`,
  staged_backups_not_merged: ({ staged, original, cause }) =>
    `The staging folder still has backups that weren't merged into the target (${staged}). The original backups were kept in ${original}${because(cause)}`,
  backups_not_copied: ({ original }) => `The original backups weren't copied and were kept in ${original}`,
  backups_missing: ({ target, original }) => `The target doesn't have these backups (${target}). The original backups were kept in ${original}`,
  backups_unreachable: ({ cause, original }) => `The backups in the target can't be accessed (${cause}). The original backups were kept in ${original}`,
  backups_unflushed: ({ cause }) => `The original backups won't be deleted until the next time ${APP_NAME_EN} opens, because the backups in the target couldn't be written to disk: ${cause}`,
  instance_unflushed: ({ cause }) => `The original files won't be deleted until the next time ${APP_NAME_EN} opens, because the instance in the target couldn't be written to disk: ${cause}`,
  instance_missing: "The target doesn't have this instance, so the original files were kept",
  instance_unreachable: ({ cause }) => `The instance in the target can't be accessed (${cause}), so the original files were kept`,
  staged_maybe_only: "The target doesn't have this instance. The copy in the staging folder may be the only one, so it wasn't deleted",
  staged_undecided: ({ cause }) => `The instance in the target can't be accessed (${cause}), so the copy in the staging folder wasn't deleted`,
  not_from_move: "This move didn't put it there, so it wasn't deleted",
} satisfies Copy<typeof zh.MOVE_FOLLOW_UP_COPY>;

export const JSON_KIND_COPY = {
  null: "null",
  bool: "a Boolean value",
  number: "a number",
  string: "a string",
  array: "an array",
  object: "an object",
} satisfies Copy<typeof zh.JSON_KIND_COPY>;

export const STAMP_PROBLEM_COPY = {
  read_failed: ({ error }) => `the file couldn't be read: ${error}`,
  not_json: ({ error }) => `not valid JSON: ${error}`,
  not_object: ({ found }) => `found ${found} instead of a JSON object`,
  no_number: "data_format is missing",
  not_integer: ({ found }) => `data_format is ${found}, not an integer`,
  out_of_range: ({ found }) => `data_format isn't an integer from 1 to 4294967295: ${found}`,
} satisfies Copy<typeof zh.STAMP_PROBLEM_COPY>;

export const ROLLBACK_BLOCK_COPY = {
  reverted: "This update has already been rolled back",
  superseded: ({ file_name }) => `${file_name} has been updated again since then. Roll back the later update first`,
  backup_missing: ({ backup }) => `The backup file ${backup} is no longer in the mods folder`,
  install: "Installs can't be rolled back. Remove the files",
  remove: "Removals can't be rolled back",
  rollback: "A rollback can't be rolled back",
} satisfies Copy<typeof zh.ROLLBACK_BLOCK_COPY>;

export const MIGRATION_LOOKUP_COPY = {
  truncated: "This mod has too many versions on the platform, so not all of them could be loaded",
} satisfies Copy<typeof zh.MIGRATION_LOOKUP_COPY>;

export const PUBLISH_STAGE_COPY = {
  hash: ({ count }) => `Reading and hashing ${files(count)}`,
  query_modrinth: ({ count }) => `Looking up ${mods(count)} on Modrinth`,
  query_curseforge: ({ count }) => `Looking up ${files(count)} on CurseForge`,
  write: ({ count }) => `Writing the manifest and ${count === 1 ? "1 new self-hosted file" : `${count} new self-hosted files`}`,
  verify: "Signing and verifying the manifest",
  published: ({ path }) => `Published to ${path}`,
} satisfies Copy<typeof zh.PUBLISH_STAGE_COPY>;
