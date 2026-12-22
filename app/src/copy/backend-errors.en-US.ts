// 后端错误码的英文正文，一个码一条。码表是 app/src-tauri/src/commands/error.rs 的 code 模块与 auth_code，加上
// crates/petalfall-core/src/launch.rs 的 FailureCode（启动与崩溃排查失败时直接用作错误码）；backend-errors.test.ts 核对一条不缺、不多。
// 一个码往往对应后端好几句原文，译文要盖得住这些情形。detail 里后端成句的中文原因（多数 reason、entry、what）不写出来，
// 只写路径、名字、版本、数字与外部服务器给的原话；完整的一份在「复制错误信息」里。

import { formatBytes } from "../domain/format";
import { APP_NAME_EN } from "../lib/app-info";
import { INSTANCE_NAME_ERROR, INSTANCE_NAME_UNREADABLE, SETTINGS_SECTION_LABEL } from "./common.en-US";
import { DATA_FORMAT_TASK_FAILURE } from "./data-format.en-US";
import { byKind, withDetail, within, type ErrorText, type LaunchCauseText } from "./error-detail";
import { fileUnavailableText } from "./pack-source";

/** 一句话里最多点几个名字，其余写总数。 */
const NAMED = 3;

const LIST = new Intl.ListFormat("en-US", { type: "conjunction" });

/** 点名：“A”, “B”, “C”, and 2 others。 */
function listed(names: readonly string[]): string {
  const shown = names.slice(0, NAMED).map((name) => `“${name}”`);
  const rest = names.length - shown.length;
  return LIST.format(rest === 0 ? shown : [...shown, `${rest} ${rest === 1 ? "other" : "others"}`]);
}

/** 实例名不满足的规则，一条规则一句。 */
const INSTANCE_NAME: Readonly<Record<string, ErrorText>> = {
  ...INSTANCE_NAME_ERROR,
  unreadable: withDetail({ char: "text" }, ({ char }) => INSTANCE_NAME_UNREADABLE.error(char), "The instance name contains a character that Java can't read on this computer. Use a different character"),
};

const INTERNAL = `Something went wrong in ${APP_NAME_EN}. If this keeps happening, please report it and include the error details.`;
const APP_NOT_APPROVED = `The Microsoft app that ${APP_NAME_EN} uses isn't approved to access Minecraft services (Invalid app registration).`;
const CLIENT_ID_MISSING = `This build doesn't include a client_id for Microsoft sign-in. Enter one in Settings > ${SETTINGS_SECTION_LABEL.general} > Advanced, or set the PETALFALL_MSA_CLIENT_ID environment variable.`;
const LOADER_REINSTALL = "They can only be created by the loader's installer, so the loader needs to be reinstalled.";
const UPDATES_OFF = "so automatic updates are turned off";
const SOURCE_BEHIND = "The update source hasn't caught up yet.";
const LOCAL_MOD_REFUSED = "The file can't be added. It isn't a usable .jar file, or the instance already has this mod or a file with the same name.";
const LOCAL_PACK_REFUSED = "The file can't be added. It isn't a usable resource pack or shader pack, or a file with the same name already exists.";
const PACK_FOLDER_IS_POOL = "The instance's pack folder is the shared pool itself. Remove the pack from the shared pool instead.";
const SIGNED_MANIFEST_INVALID = "The modpack manifest isn't valid, so it can't be applied.";
const WORLD_ENTRY_UNPACKABLE = "The world contains an item that can't be packed.";

/** 账户不能以离线方式进单人的一种原因。 */
const offlineRefused = (why: string): ErrorText =>
  withDetail({ account: "text" }, ({ account }) => `${account} can't start singleplayer offline: ${why}`, `This account can't start singleplayer offline: ${why}`);

/** 实例被占着的一种情形，is 是从 be 动词起的谓语。 */
const instanceBusy = (is: string): ErrorText => withDetail({ id: "text" }, ({ id }) => `“${id}” ${is}. Try again later.`, `The instance ${is}. Try again later.`);

/** 会话表不收这次启动的一种情形：挡住它的那一局还在加载或已经在运行。 */
const gameBusy = (rule: string): ErrorText =>
  byKind(
    "phase",
    {
      loading: withDetail({ version_id: "text" }, ({ version_id }) => `“${version_id}” is starting. ${rule}`, rule),
      running: withDetail({ version_id: "text" }, ({ version_id }) => `“${version_id}” is running. ${rule}`, rule),
    },
    rule,
  );

/** 命令连不上与等不到响应的两种，who 是对方。 */
const unreachable = (who: string) => ({ connect: `Couldn't connect to ${who}.`, timeout: `Timed out while waiting for ${who}.` });

const noSpace = (where: string): ErrorText =>
  withDetail({ needed: "number", available: "number" }, ({ needed, available }) => `Not enough space on ${where}: ${formatBytes(needed)} needed, ${formatBytes(available)} free.`, `Not enough space on ${where}.`);

/** 用户填的、选的用不了：后端在 detail.reason 里说明是哪一种。 */
const INVALID_ARGUMENT: ErrorText = byKind(
  "reason",
  {
    offline_account: offlineRefused("offline accounts aren't verified in the first place."),
    relogin_required: offlineRefused("the sign-in has expired. Sign in again."),
    no_recent_failure: offlineRefused("there's no record of a recent failed verification for it. Try launching again first."),
    unreadable: "The image couldn't be read.",
    too_large: "The image file is too large.",
    unsupported_format: "This image format isn't supported.",
    decode_failed: "The image couldn't be decoded. It may be damaged, or its dimensions may be too large.",
    bad_size: withDetail({ width: "number", height: "number" }, ({ width, height }) => `The image is ${width} × ${height} pixels, which isn't a supported size.`, "The size of the image isn't supported."),
    unknown_draft: "The selected image is no longer available. Choose the image again.",
    expired: "The sign-in has expired. Sign in again before changing the skin or cape.",
    scale_too_large: withDetail(
      { percent: "number" },
      ({ percent }) => `The display doesn't have enough room to show the interface at ${percent}%. Choose a smaller scale.`,
      "The display doesn't have enough room to show the interface at this scale. Choose a smaller one.",
    ),
    bad_auth_server: withDetail({ url: "text" }, ({ url }) => `“${url}” isn't a valid web address.`, "The server address isn't a valid web address."),
    bad_proxy_host: withDetail(
      { host: "text" },
      ({ host }) => `“${host}” isn't a valid proxy host. Enter only a host name or an IP address, and enter the port separately.`,
      "The proxy host isn't valid. Enter only a host name or an IP address, and enter the port separately.",
    ),
    bad_proxy_port: withDetail({ port: "number" }, ({ port }) => `The proxy port must be between 1 and 65535, not ${port}.`, "The proxy port must be between 1 and 65535."),
    proxy_incomplete: "Enter both the host and the port of the proxy.",
    bad_proxy_address: withDetail({ url: "text" }, ({ url }) => `“${url}” isn't a valid proxy address. Check the host and the port.`, "The proxy address isn't valid. Check the host and the port."),
    java_missing: withDetail({ path: "text" }, ({ path }) => `${path} no longer exists. Choose another Java.`, "This Java no longer exists. Choose another one."),
    world_missing: withDetail({ world: "text" }, ({ world }) => `The world “${world}” doesn't exist.`, "The world doesn't exist."),
    screenshot_missing: withDetail(
      { file_name: "text" },
      ({ file_name }) => `The screenshot ${file_name} no longer exists. It may have been moved or deleted.`,
      "The screenshot no longer exists. It may have been moved or deleted.",
    ),
    launch_log_missing: "The log of this launch is no longer kept.",
    not_launcher_output: `Only files created by ${APP_NAME_EN} can be shown in their folder. The file may have been moved or deleted.`,
    dest_parent_missing: "The folder to export to doesn't exist.",
    dest_inside_world: "A world can't be exported into its own folder. Choose another location.",
    plugin_preview_expired: "The installation preview has expired. Choose the plugin again.",
    plugin_changed: withDetail({ id: "text" }, ({ id }) => `The plugin ${id} was just changed. Try again.`, "The plugin was just changed. Try again."),
  },
  withDetail(
    { address: "text" },
    ({ address }) => `“${address}” isn't a valid server address.`,
    "One of the values provided can't be used. Check what was entered. If this keeps happening, please report it and include the error details.",
  ),
);

export const BACKEND_ERROR_TEXT = {
  // ---------------------------------------------------------------- 通用
  cancelled: "The operation was canceled.",
  // 界面传错参数是程序缺陷，一句通用话；用户自己填的、选的用不了时，后端在 detail 里说明是哪一种。
  // rule 是填写规则的码，实例名、导出与发布的各项同名，先按 field 分开
  invalid_argument: byKind(
    "field",
    {
      name: byKind("rule", INSTANCE_NAME, INVALID_ARGUMENT),
      pack_name: byKind(
        "rule",
        {
          empty: "Enter a modpack name.",
          too_long: withDetail({ max: "number" }, ({ max }) => `The modpack name can have up to ${max} characters.`, "The modpack name is too long."),
          control_char: "The modpack name contains a tab or another control character. Remove it and try again.",
        },
        INVALID_ARGUMENT,
      ),
      version: byKind(
        "rule",
        {
          empty: "Enter a version number.",
          too_long: withDetail({ max: "number" }, ({ max }) => `The version number can have up to ${max} characters.`, "The version number is too long."),
          control_char: "The version number contains a tab or another control character. Remove it and try again.",
        },
        INVALID_ARGUMENT,
      ),
      summary: byKind(
        "rule",
        { too_long: withDetail({ max: "number" }, ({ max }) => `The summary can have up to ${max} characters.`, "The summary is too long.") },
        INVALID_ARGUMENT,
      ),
      destination: byKind("rule", { empty: "Choose an output location.", relative: "The output location must be a full path, starting with the drive letter." }, INVALID_ARGUMENT),
      level_name: byKind(
        "reason",
        {
          empty: "Enter a world name.",
          too_long: "The world name can have up to 128 characters.",
          control_char: "The world name contains a line break or another control character. Remove it and try again.",
        },
        INVALID_ARGUMENT,
      ),
    },
    INVALID_ARGUMENT,
  ),
  internal: INTERNAL,
  // Tauri 自己的错误、前端记下的失败：没有后端错误码
  unknown: INTERNAL,
  task_conflict: "The same task is already running. Wait for it to finish.",
  task_journal_invalid: withDetail(
    { path: "text" },
    ({ path }) => `The saved task list ${path} can't be read. It's damaged or was saved by a different version.`,
    "The saved task list can't be read. It's damaged or was saved by a different version.",
  ),
  io: withDetail({ path: "text" }, ({ path }) => `Couldn't read or write ${path}.`, "A file or folder couldn't be read or written."),
  hash_mismatch: "A file failed checksum verification.",
  data_dir_missing: "The LOCALAPPDATA environment variable isn't set, so the data folder can't be located.",
  base: "The network component couldn't be started, or a download address or file checksum couldn't be processed.",
  version_json_invalid: "The version JSON can't be parsed, or the version it inherits from is missing or forms a loop.",
  json_file_invalid: withDetail({ path: "text" }, ({ path }) => `Couldn't parse ${path}.`, "A JSON file couldn't be parsed."),
  system_clock: "The system time is out of range. Correct the date and time of this computer.",
  platform_unsupported: "This isn't supported on the current operating system. Microsoft sign-in credentials can only be encrypted on Windows.",
  memory_unavailable: "Couldn't read the memory information of this computer.",
  open_failed: withDetail({ path: "text" }, ({ path }) => `Couldn't open ${path}.`, withDetail({ url: "text" }, ({ url }) => `Couldn't open ${url}.`, "Couldn't open the folder or link.")),
  clipboard_failed: "Couldn't copy to the clipboard. Another program may be using it. Try again later.",

  // ---------------------------------------------------------------- 配置
  config_io: withDetail({ path: "text" }, ({ path }) => `Couldn't read or write the settings file ${path}.`, "Couldn't read or write the settings file."),
  config_invalid: withDetail({ path: "text" }, ({ path }) => `Couldn't parse the settings file ${path}.`, "Couldn't parse the settings file."),
  config_serialize: "The settings couldn't be prepared for saving.",

  // ---------------------------------------------------------------- 下载与网络
  download_failed: byKind(
    "network",
    unreachable("the download source"),
    withDetail({ status: "number" }, ({ status }) => `The download failed. The server returned HTTP ${status}.`, "The download failed."),
  ),
  network_failed: byKind(
    "network",
    {
      connect: withDetail({ url: "text" }, ({ url }) => `Couldn't connect to ${url}.`, "Couldn't connect to the server."),
      timeout: withDetail({ url: "text" }, ({ url }) => `Timed out while waiting for ${url}.`, "Timed out while waiting for the server."),
    },
    withDetail({ url: "text" }, ({ url }) => `The request to ${url} failed.`, "The network request failed."),
  ),
  feed_invalid: withDetail({ url: "text" }, ({ url }) => `The content returned by ${url} is too large or can't be parsed.`, "The content returned by the server is too large or can't be parsed."),
  remote_pack_unreadable: withDetail({ url: "text" }, ({ url }) => `Couldn't read the manifest of the modpack at ${url}.`, "Couldn't read the manifest of the modpack on the server."),
  curseforge_key_missing: "No CurseForge API key is set, so CurseForge can't be used. Set the PETALFALL_CURSEFORGE_API_KEY environment variable first.",
  // 官方构建内置了密钥，玩家换不了；与任务失败原因同一说法，状态码与被拒的地址留在「复制错误信息」里
  curseforge_key_rejected: `Couldn't connect to CurseForge. Updating ${APP_NAME_EN} may fix this.`,
  distribution_blocked: withDetail(
    { files: "files" },
    ({ files }) => `Some files can't be downloaded by launchers because their authors don't allow it. Please download them from the CurseForge website: ${listed(files)}.`,
    "Some files can't be downloaded by launchers because their authors don't allow it. Please download them from the CurseForge website.",
  ),

  // ---------------------------------------------------------------- 安装与加载器
  install_failed: byKind(
    "network",
    unreachable("the download source"),
    byKind(
      "reason",
      {
        optifine_build_not_found: withDetail(
          { mc_version: "text", edition: "text" },
          ({ mc_version, edition }) => `OptiFine ${edition} for Minecraft ${mc_version} wasn't found.`,
          "The selected version of OptiFine wasn't found.",
        ),
        optifine_loader_unsupported: withDetail(
          { loader: "text" },
          ({ loader }) => `OptiFine can't be installed with ${loader}. It can only be installed on its own, or with Forge or NeoForge.`,
          "OptiFine can only be installed on its own, or with Forge or NeoForge.",
        ),
        optifine_loader_incompatible: withDetail(
          { edition: "text", loader: "text", loader_version: "text" },
          ({ edition, loader, loader_version }) => `OptiFine ${edition} doesn't support ${loader} ${loader_version}.`,
          "This version of OptiFine doesn't support the selected loader version.",
        ),
        optifine_jar_mismatch: withDetail(
          { expected: "text", found: "text" },
          ({ expected, found }) => `The OptiFine file doesn't match the selected version. Expected ${expected}, but found ${found}.`,
          withDetail(
            { expected: "text" },
            ({ expected }) => `The OptiFine file doesn't match the selected version. Expected ${expected}, but the version in the file couldn't be read.`,
            "The OptiFine file doesn't match the selected version.",
          ),
        ),
        optifine_patch_failed: withDetail({ exit_code: "number" }, ({ exit_code }) => `The OptiFine patcher failed (exit code ${exit_code}).`, "The OptiFine patcher failed."),
      },
      // 列版本、列加载器时也会报，那时没有在安装什么
      byKind(
        "stage",
        { metadata: "The download source didn't return a usable response." },
        "The installation didn't finish. Some files couldn't be downloaded or processed, or the loader's installer failed. If a game with the same loader version is running, close it and try again.",
      ),
    ),
  ),
  install_unsafe_path: withDetail(
    { path: "text" },
    ({ path }) => `A version file contains “${path}”, which leads outside the game directory. Nothing was written there.`,
    "A version file contains a path that leads outside the game directory. Nothing was written there.",
  ),
  loader_version_not_found: "The loader has no version for this game version yet.",
  loader_library_missing: withDetail(
    { path: "text" },
    ({ path }) => `Files that come with the loader are missing or damaged (${path}). ${LOADER_REINSTALL}`,
    `Files that come with the loader are missing or damaged. ${LOADER_REINSTALL}`,
  ),
  version_not_installed: withDetail({ id: "text" }, ({ id }) => `“${id}” isn't installed.`, "This version isn't installed."),

  // ---------------------------------------------------------------- Java 与显卡
  java_failed: byKind("network", unreachable("the Java download source"), "Java couldn't be detected, or the Java runtime couldn't be downloaded."),
  java_missing: withDetail(
    { major: "number" },
    ({ major }) => `Java ${major} wasn't found, and “Download Java automatically” is off in Settings > ${SETTINGS_SECTION_LABEL.java}. Turn it on, or install Java ${major} manually.`,
    `The required Java version wasn't found, and “Download Java automatically” is off in Settings > ${SETTINGS_SECTION_LABEL.java}. Turn it on, or install the required version manually.`,
  ),
  java_path_invalid: byKind(
    "reason",
    {
      not_absolute: withDetail({ path: "text" }, ({ path }) => `The Java path must be a full path, not ${path}.`, "The Java path must be a full path."),
      not_java_executable: withDetail({ path: "text" }, ({ path }) => `Only java.exe or javaw.exe can be added, not ${path}.`, "Only java.exe or javaw.exe can be added."),
      not_found: withDetail({ path: "text" }, ({ path }) => `${path} doesn't exist.`, "This file doesn't exist."),
      probe_failed: withDetail({ path: "text" }, ({ path }) => `${path} couldn't be recognized as Java.`, "This file couldn't be recognized as Java."),
      probe_timeout: withDetail({ path: "text" }, ({ path }) => `${path} took too long to report its version.`, "This Java took too long to report its version."),
    },
    "This Java can't be used.",
  ),
  java_runtime_incomplete: withDetail(
    { path: "text", missing: "names" },
    ({ path, missing }) => `${path} is missing ${listed(missing)}. This Java may not be fully installed.`,
    "Some files of this Java are missing. It may not be fully installed.",
  ),
  gpu_query_failed: withDetail({ hresult: "text" }, ({ hresult }) => `Couldn't read the graphics card information (${hresult}).`, "Couldn't read the graphics card information."),

  // ---------------------------------------------------------------- 启动
  launch_failed: "The game process couldn't be started or stopped, or the session log couldn't be read.",
  precheck_failed: "The checks before launch found a problem, so the game wasn't started.",
  quick_play_unsupported: byKind(
    "mode",
    {
      singleplayer: withDetail({ version_id: "text" }, ({ version_id }) => `“${version_id}” can't open a world directly. Quick Play requires Minecraft 1.20 or later.`, "This version can't open a world directly. Quick Play requires Minecraft 1.20 or later."),
      multiplayer: withDetail({ version_id: "text" }, ({ version_id }) => `“${version_id}” can't join a server directly.`, "This version can't join a server directly."),
    },
    "This version can't open a world or join a server directly.",
  ),
  world_name_unencodable: withDetail(
    { char: "text" },
    ({ char }) => `Can't open the world directly: “${char}” in its folder name isn't supported by the system code page. Start the game and open the world from the singleplayer list, or rename the folder.`,
    "Can't open the world directly: its folder name contains a character that the system code page doesn't support. Start the game and open the world from the singleplayer list, or rename the folder.",
  ),
  busy: byKind(
    "reason",
    {
      limit: gameBusy("Only one game can run at a time."),
      loading: gameBusy("Other instances can be started after it finishes loading."),
      working_dir: gameBusy("It uses the same game folder as this instance. To run both at the same time, turn on version isolation for one of them."),
      reattaching: `${APP_NAME_EN} is reconnecting to a game that was already running before it closed. Try again later.`,
    },
    "Another game is starting or running. Try again later.",
  ),
  java_pinned_missing: withDetail({ path: "text" }, ({ path }) => `The selected Java wasn't found at ${path}.`, "The selected Java wasn't found."),
  java_too_old: withDetail(
    { mc_version: "text", major: "number", current: "number" },
    ({ mc_version, major, current }) => `Minecraft ${mc_version} requires Java ${major} or later, but Java ${current} is selected.`,
    "The selected Java is too old for this version of Minecraft.",
  ),
  account_relogin: withDetail({ account: "text" }, ({ account }) => `The sign-in for ${account} has expired. Sign in again.`, "The sign-in has expired. Sign in again."),
  account_refresh_network: "The account can't be verified without a network connection. Connect to the internet and try again.",
  account_service_down: withDetail(
    { status: "number" },
    ({ status }) => `The sign-in service is temporarily unavailable (HTTP ${status}), so the account can't be verified.`,
    "The sign-in service is temporarily unavailable, so the account can't be verified.",
  ),
  account_app_not_approved: APP_NOT_APPROVED,
  account_client_id_missing: CLIENT_ID_MISSING,
  files_offline: withDetail(
    { count: "number" },
    ({ count }) => `${count} ${count === 1 ? "file is" : "files are"} still missing, and no download source can be reached.`,
    "Some files are still missing, and no download source can be reached.",
  ),
  files_failed: withDetail({ count: "number" }, ({ count }) => `${count} ${count === 1 ? "file" : "files"} couldn't be downloaded.`, "Some files couldn't be downloaded."),
  disk_full: withDetail({ drive: "text", needed_bytes: "number" }, ({ drive, needed_bytes }) => `There isn't enough space on ${drive} (${formatBytes(needed_bytes)} more needed).`, "There isn't enough disk space."),
  version_broken: "The version JSON is missing the launch entry point, or it's damaged and can't be parsed.",
  path_unsupported: withDetail(
    { char: "text", path: "text" },
    ({ char, path }) => `Java can't read ${path} because the system code page doesn't support “${char}”. Rename the instance or choose a different game directory to avoid this character.`,
    "A path contains a character that the system code page doesn't support, so Java can't read it. Rename the instance or choose a different game directory.",
  ),
  spawn_failed: "The game process couldn't be started.",
  pre_launch_failed: withDetail(
    { exit_code: "number" },
    ({ exit_code }) => `The pre-launch command exited with code ${exit_code}. The launch was stopped.`,
    "The pre-launch command couldn't run. The launch was stopped.",
  ),
  natives_in_use: withDetail(
    { instance: "text" },
    ({ instance }) => `“${instance}” is running with the same native libraries as this instance, and this launch needs to update them. Stop “${instance}” first.`,
    "Another running game uses the same native libraries as this instance, and this launch needs to update them. Stop that game first.",
  ),

  // ---------------------------------------------------------------- 游戏目录与数据格式
  invalid_game_directory: byKind(
    "problem",
    {
      empty: "The game directory can't be empty.",
      not_absolute: withDetail({ path: "text" }, ({ path }) => `The game directory must be a full path, not ${path}.`, "The game directory must be a full path."),
      contains_bang: withDetail(
        { path: "text" },
        ({ path }) => `${path} can't be used as the game directory. Java can't read game files from a path that contains “!”.`,
        "Java can't read game files from a path that contains “!”. Choose a different game directory.",
      ),
      unavailable: withDetail({ path: "text" }, ({ path }) => `The game directory ${path} can't be accessed right now.`, "The game directory can't be accessed right now."),
    },
    "This game directory can't be used.",
  ),
  // 带着 detail 时由 state/errors 写出目录与版本，走到这里的是任务日志里只有码的那些
  game_dir_data_too_new: () => `${DATA_FORMAT_TASK_FAILURE.game_dir_data_too_new}.`,
  data_format_unreadable: () => `${DATA_FORMAT_TASK_FAILURE.data_format_unreadable}.`,
  game_dir_changed: withDetail(
    { expected: "text", current: "text" },
    ({ expected, current }) => `This was started in the game directory ${expected}, but the current one is ${current}. Nothing was changed.`,
    "The game directory was switched after this was started. Nothing was changed.",
  ),

  // ---------------------------------------------------------------- 实例
  // 升级后退不回来、读不懂版本 JSON 或补不全、移不进回收站三种各有自己的 detail，其余是读写实例目录失败
  instance_failed: withDetail(
    { id: "text", revert: "text" },
    ({ id }) => `The upgrade of “${id}” didn't finish, and the instance couldn't be fully returned to its previous state.`,
    withDetail(
      { id: "text", reason: "text" },
      ({ id }) => `The version files of “${id}” are missing or damaged, so it can't be used.`,
      withDetail({ path: "text", reason: "text" }, ({ path }) => `Couldn't move ${path} to the Recycle Bin.`, "The files of the instance couldn't be read or written."),
    ),
  ),
  instance_busy: byKind(
    "activity",
    {
      installing: instanceBusy("is being installed"),
      repairing: instanceBusy("is downloading missing files"),
      renaming: instanceBusy("is being renamed"),
      deleting: instanceBusy("is being deleted"),
      launching: instanceBusy("is starting"),
      running: instanceBusy("is running"),
      modifying: instanceBusy("is being changed or exported"),
      inherited: withDetail({ id: "text", used_by: "text" }, ({ id, used_by }) => `“${id}” is being used by “${used_by}”. Try again later.`, instanceBusy("is being used by another instance")),
      backing_up: instanceBusy("is processing worlds"),
      moving: instanceBusy("is being moved to another game directory"),
      cloning: instanceBusy("is being duplicated"),
      upgrading: instanceBusy("is being upgraded to another game version"),
    },
    instanceBusy("is in use"),
  ),
  instance_has_dependents: withDetail(
    { id: "text", dependents: "names" },
    ({ id, dependents }) => `“${id}” can't be renamed or deleted because other instances depend on it: ${listed(dependents)}.`,
    "The instance can't be renamed or deleted because other instances depend on it.",
  ),
  game_dir_cleaning: "Unused files in the game directory are being cleaned up. Try again later.",
  instance_name_invalid: byKind("rule", INSTANCE_NAME, withDetail({ name: "text" }, ({ name }) => `“${name}” can't be used as an instance name.`, "This instance name can't be used.")),
  play_records_failed: withDetail(
    { renamed_to: "text" },
    ({ renamed_to }) => `The instance was renamed to “${renamed_to}”, but its play history couldn't be updated.`,
    "The instance was renamed or deleted, but its play history couldn't be updated.",
  ),
  template_source_empty: withDetail(
    { id: "text" },
    ({ id }) => `The game folder of “${id}” has no options.txt or server list yet. Start the game once, then save again.`,
    "The game folder of the instance has no options.txt or server list yet. Start the game once, then save again.",
  ),
  server_list_invalid: withDetail({ path: "text" }, ({ path }) => `Couldn't parse the server list ${path}.`, "Couldn't parse the server list."),
  game_settings_backup_missing: withDetail(
    { id: "text" },
    ({ id }) => `Couldn't restore the game options of “${id}”: no backup from before the options were applied was found.`,
    "Couldn't restore the game options: no backup from before the options were applied was found.",
  ),
  server_not_pinned: withDetail({ address: "text" }, ({ address }) => `The server “${address}” isn't pinned.`, "This server isn't pinned."),
  instance_move_blocked: within(
    "blocker",
    byKind(
      "kind",
      {
        same_directory: "The instance can't be moved: it's already in the target game directory.",
        target_inside_source: "The instance can't be moved: the target game directory is inside the instance's own folder.",
        name_taken: "The instance can't be moved: the target game directory already has a version with the same name.",
        has_dependents: withDetail({ dependents: "names" }, ({ dependents }) => `The instance can't be moved: other instances depend on it: ${listed(dependents)}.`, "The instance can't be moved: other instances depend on it."),
        links: withDetail(
          { paths: "names" },
          ({ paths }) => `The instance can't be moved: it contains symbolic links or directory junctions: ${listed(paths)}.`,
          "The instance can't be moved: it contains symbolic links or directory junctions.",
        ),
        base_conflict: withDetail(
          { bases: "names" },
          ({ bases }) => `The instance can't be moved: the target game directory has different or damaged versions with the same names as the ones it depends on: ${listed(bases)}.`,
          "The instance can't be moved: the target game directory has a different or damaged version with the same name as one it depends on.",
        ),
        insufficient_space: noSpace("the target drive"),
        pending: "The instance can't be moved: its previous move hasn't finished.",
        source_changed: "The instance can't be moved: the game directory was switched after the move was started.",
        data_too_new: `The instance can't be moved: the target game directory has been used by a newer version of ${APP_NAME_EN}.`,
        data_format_unreadable: "The instance can't be moved: the data format record in the target game directory can't be read.",
      },
      "The instance can't be moved.",
    ),
  ),
  instance_move_verify_failed: withDetail({ path: "text" }, ({ path }) => `The copied file ${path} doesn't match the original.`, "A copied file doesn't match the original."),
  instance_clone_blocked: within(
    "blocker",
    byKind(
      "kind",
      {
        not_ready: "The instance can't be duplicated: it needs to be repaired first.",
        links: withDetail(
          { paths: "names" },
          ({ paths }) => `The instance can't be duplicated: its folder contains symbolic links or directory junctions: ${listed(paths)}.`,
          "The instance can't be duplicated: its folder contains symbolic links or directory junctions.",
        ),
        insufficient_space: noSpace("the drive"),
      },
      "The instance can't be duplicated.",
    ),
  ),
  instance_upgrade_blocked: within(
    "blocker",
    byKind(
      "kind",
      {
        not_ready: "The instance can't be upgraded: it needs to be repaired first.",
        not_isolated: "The instance can't be upgraded: version isolation is off, so its mods and worlds are shared with other instances.",
        has_dependents: withDetail({ dependents: "names" }, ({ dependents }) => `The instance can't be upgraded: other instances depend on it: ${listed(dependents)}.`, "The instance can't be upgraded: other instances depend on it."),
        external_loader: withDetail(
          { name: "text" },
          ({ name }) => `The instance can't be upgraded: it has ${name} installed, and only Fabric, Quilt, Forge, and NeoForge are supported.`,
          "The instance can't be upgraded: only Fabric, Quilt, Forge, and NeoForge are supported.",
        ),
        current_unknown: "The instance can't be upgraded: its current game version or loader can't be read.",
        same_as_current: "The target is the same as the current version.",
      },
      "The instance can't be upgraded.",
    ),
  ),
  upgrade_not_revertible: withDetail(
    { id: "text" },
    ({ id }) => `The upgrade of “${id}” can't be rolled back. The instance has changed since then, or the upgrade record is missing or damaged.`,
    "The upgrade can't be rolled back. The instance has changed since then, or the upgrade record is missing or damaged.",
  ),

  // ---------------------------------------------------------------- 存档与备份
  world_not_found: withDetail({ version_id: "text", world: "text" }, ({ version_id, world }) => `The world “${world}” wasn't found in “${version_id}”.`, "The world wasn't found."),
  world_backup_not_found: withDetail(
    { id: "text", world: "text", file: "text" },
    ({ id, world, file }) => `The backup ${file} of the world “${world}” in “${id}” wasn't found.`,
    "The world backup wasn't found.",
  ),
  world_backup_corrupt: withDetail(
    { path: "text" },
    ({ path }) => `The world backup ${path} is damaged or contains items that can't be extracted.`,
    "The world backup is damaged or contains items that can't be extracted.",
  ),
  world_in_use: withDetail({ path: "text" }, ({ path }) => `The world ${path} is open in the game. Close the game and try again.`, "The world is open in the game. Close the game and try again."),
  level_dat_unreadable: withDetail(
    { path: "text" },
    ({ path }) => `Couldn't read the world file ${path}, or it doesn't record which data packs are enabled.`,
    "Couldn't read the world file, or it doesn't record which data packs are enabled.",
  ),
  world_restore_incomplete: withDetail(
    { path: "text", staged: "text" },
    ({ path, staged }) => `The original world was moved to the Recycle Bin, but the restored world couldn't be moved to ${path}. It's still in ${staged}.`,
    "The original world was moved to the Recycle Bin, but the restored world couldn't be moved into place. It's still in the temporary folder.",
  ),
  world_backups_not_moved: withDetail(
    { renamed_to: "text", path: "text" },
    ({ renamed_to, path }) => `The instance was renamed to “${renamed_to}”, but its world backups couldn't be moved along. They're still in ${path}.`,
    "The instance was renamed, but its world backups couldn't be moved along.",
  ),
  world_unusable: byKind(
    "problem",
    {
      archive: withDetail({ path: "text" }, ({ path }) => `Couldn't read ${path}. It may be damaged or isn't a .zip file.`, "Couldn't read the archive. It may be damaged or isn't a .zip file."),
      no_world: withDetail({ path: "text" }, ({ path }) => `No world was found in ${path}. A world folder contains a level.dat file.`, "No world was found. A world folder contains a level.dat file."),
      level: withDetail({ world: "text" }, ({ world }) => `The level.dat of “${world}” can't be read. The world may be damaged.`, "The level.dat of the world can't be read. The world may be damaged."),
      entry: withDetail(
        { path: "text", entry: "text" },
        ({ path, entry }) => `${path} contains an item that can't be copied safely: ${entry}.`,
        "The source contains an item that can't be copied safely.",
      ),
      gone: withDetail({ path: "text", world: "text" }, ({ path, world }) => `“${world}” is no longer in ${path}. Choose the worlds again.`, "The selected world is no longer there. Choose the worlds again."),
    },
    "The selected worlds can't be used.",
  ),
  world_entry_unpackable: byKind(
    "rule",
    {
      symlink: withDetail({ path: "text", entry: "text" }, ({ path, entry }) => `${path} contains a symbolic link, which can't be packed: ${entry}.`, WORLD_ENTRY_UNPACKABLE),
      not_unicode: withDetail({ path: "text", entry: "text" }, ({ path, entry }) => `${path} contains an item whose name isn't valid Unicode, so it can't be packed: ${entry}.`, WORLD_ENTRY_UNPACKABLE),
    },
    WORLD_ENTRY_UNPACKABLE,
  ),

  // ---------------------------------------------------------------- Mod 与资源平台
  mod_platform_failed: byKind("network", unreachable("Modrinth or CurseForge"), "A request to Modrinth or CurseForge failed, or a mod file couldn't be read or changed."),
  mod_version_not_found: withDetail(
    { platform: "text", project_id: "text", version_id: "text" },
    ({ platform, project_id, version_id }) => `Version ${version_id} of project ${project_id} wasn't found on ${platform}.`,
    "This version wasn't found on the platform.",
  ),
  mod_state_conflict: "The mod can't be enabled or disabled because a file with the new name already exists.",
  mod_file_busy: withDetail(
    { path: "text" },
    ({ path }) => `${path} is in use by another program, possibly a running game. Stop the game and try again.`,
    "The mod file is in use by another program, possibly a running game. Stop the game and try again.",
  ),
  local_mod_refused: byKind(
    "reason",
    {
      not_jar: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} isn't a .jar file.`, LOCAL_MOD_REFUSED),
      unusable_name: withDetail({ file_name: "text" }, ({ file_name }) => `“${file_name}” isn't a file name that can be used in the mods folder.`, LOCAL_MOD_REFUSED),
      not_file: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} isn't a file.`, LOCAL_MOD_REFUSED),
      empty: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} is an empty file.`, LOCAL_MOD_REFUSED),
      name_taken: withDetail({ file_name: "text" }, ({ file_name }) => `The mods folder already has ${file_name}. Remove that file before adding this one.`, LOCAL_MOD_REFUSED),
      mod_installed: withDetail({ existing: "text" }, ({ existing }) => `The instance already has the same mod (${existing}). Remove that mod before adding this one.`, LOCAL_MOD_REFUSED),
    },
    LOCAL_MOD_REFUSED,
  ),
  local_pack_refused: byKind(
    "reason",
    {
      not_pack: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} isn't a resource pack or shader pack.`, LOCAL_PACK_REFUSED),
      data_pack: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} is a data pack. Data packs go in a world's datapacks folder.`, LOCAL_PACK_REFUSED),
      modpack: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} is a modpack. Import it from Discover.`, LOCAL_PACK_REFUSED),
      unreadable: withDetail({ file_name: "text" }, ({ file_name }) => `${file_name} can't be read as a .zip file.`, LOCAL_PACK_REFUSED),
      unusable_name: withDetail(
        { file_name: "text", folder: "text" },
        ({ file_name, folder }) => `“${file_name}” isn't a name that can be used in the ${folder} folder.`,
        LOCAL_PACK_REFUSED,
      ),
      name_taken: withDetail(
        { file_name: "text", folder: "text" },
        ({ file_name, folder }) => `The ${folder} folder already has ${file_name}. Remove that file before adding this one.`,
        LOCAL_PACK_REFUSED,
      ),
    },
    LOCAL_PACK_REFUSED,
  ),
  pack_settings_missing: byKind(
    "kind",
    {
      resource_pack: "The game hasn't created options.txt yet. Launch the game once before enabling resource packs.",
      shader: "The shader mod hasn't created its settings file yet. Launch the game once before changing the shader pack.",
    },
    "The game hasn't created its settings file yet. Launch the game once and try again.",
  ),
  pack_folder_is_pool: byKind(
    "kind",
    {
      resource_pack: withDetail({ instances: "names" }, ({ instances }) => `The resource pack folder of ${listed(instances)} is the shared pool itself. Remove the pack from the shared pool instead.`, PACK_FOLDER_IS_POOL),
      shader: withDetail({ instances: "names" }, ({ instances }) => `The shader pack folder of ${listed(instances)} is the shared pool itself. Remove the pack from the shared pool instead.`, PACK_FOLDER_IS_POOL),
    },
    PACK_FOLDER_IS_POOL,
  ),
  unsafe_file_name: withDetail({ platform: "text", file_name: "text" }, ({ platform, file_name }) => `${platform} returned an unsafe file name: “${file_name}”.`, "The platform returned an unsafe file name."),
  mod_file_unsupported: withDetail(
    { platform: "text", file_name: "text" },
    ({ platform, file_name }) => `“${file_name}” from ${platform} isn't a .jar file, so it wasn't installed. This version only supports mods in .jar format.`,
    "The file isn't a .jar file, so it wasn't installed. This version only supports mods in .jar format.",
  ),

  // ---------------------------------------------------------------- 整合包导入与导出
  modpack_unsupported_extension: withDetail(
    { path: "text" },
    ({ path }) => `${path} isn't supported. Only .mrpack and .zip files can be imported.`,
    "Only .mrpack and .zip files can be imported.",
  ),
  modpack_manifest_missing: withDetail({ path: "text" }, ({ path }) => `${path} doesn't contain a recognizable modpack manifest.`, "The archive doesn't contain a recognizable modpack manifest."),
  modpack_manifest_invalid: withDetail(
    { document: "text" },
    ({ document }) => `Couldn't parse ${document} in the modpack.`,
    withDetail({ path: "text" }, ({ path }) => `The modpack manifest contains a duplicate path: “${path}”.`, "The modpack manifest can't be parsed or contains duplicate paths."),
  ),
  modpack_corrupt: withDetail({ path: "text" }, ({ path }) => `The modpack file ${path} is incomplete or damaged.`, "The modpack file is incomplete or damaged."),
  modpack_unsupported_compression: withDetail(
    { entry: "text", method: "number" },
    ({ entry, method }) => `The modpack uses an unsupported compression method (method ${method}) for “${entry}”. Use the original file published by the modpack's author.`,
    "The modpack uses an unsupported compression method. Use the original file published by the modpack's author.",
  ),
  modpack_unsafe_path: withDetail(
    { path: "text" },
    ({ path }) => `“${path}” in the modpack can't be installed. It's an unsafe path or a symbolic link, or it conflicts with the instance's own version files. In case of a conflict, import again with a different instance name.`,
    "The modpack contains an unsafe path or a symbolic link, or a file that conflicts with the instance's own version files. In case of a conflict, import again with a different instance name.",
  ),
  modpack_base_occupied: withDetail(
    { id: "text", inherited_by: "names" },
    ({ id, inherited_by }) =>
      `The game directory already has a version named “${id}”, but it isn't the one this modpack needs. Importing would replace its files, and other versions are based on it: ${listed(inherited_by)}. To import this modpack, move or delete those versions first. If importing is still blocked, rename “${id}” as well.`,
    withDetail(
      { id: "text" },
      ({ id }) => `The game directory already has a version named “${id}”, but it isn't the one this modpack needs. Importing would replace its files. Rename that version before importing.`,
      "The game directory already has a version with the same name as one this modpack needs, but it isn't the same version. Importing would replace its files. Rename that version before importing.",
    ),
  ),
  modpack_export_unsupported: byKind(
    "reason",
    {
      version_unknown: "This instance can't be made into a modpack because its game version couldn't be recognized.",
      loader_unsupported: withDetail(
        { loader: "text" },
        ({ loader }) => `The modpack format doesn't support ${loader}. Only Fabric, Quilt, Forge, and NeoForge are supported.`,
        "The modpack format only supports Fabric, Quilt, Forge, and NeoForge.",
      ),
      loader_version_unknown: "This instance can't be made into a modpack because its loader version couldn't be recognized.",
      multiple_loaders: "This instance has more than one loader installed, but a modpack can only include one.",
      incomplete: "The instance isn't fully installed. Repair it before exporting.",
    },
    "This instance can't be exported as a modpack.",
  ),
  modpack_export_check_failed: "The exported modpack didn't pass verification, so it was deleted.",

  // ---------------------------------------------------------------- 从其他启动器导入
  foreign_instance_invalid: withDetail({ path: "text" }, ({ path }) => `Couldn't parse ${path}. The content isn't valid.`, "The files of this instance couldn't be parsed."),
  foreign_instance_unsupported: withDetail(
    { dir: "text" },
    ({ dir }) => `${dir} can't be imported. It may not be an instance from another launcher, or the instance may be incomplete, use an unsupported loader, or contain files that conflict with the name of the new instance.`,
    "This instance can't be imported. It may be incomplete, use an unsupported loader, or contain files that conflict with the name of the new instance.",
  ),

  // ---------------------------------------------------------------- 整合包就地更新
  modpack_sync_not_platform: withDetail({ id: "text" }, ({ id }) => `“${id}” wasn't imported from a platform modpack, so it can't be updated in place.`, "The instance wasn't imported from a platform modpack, so it can't be updated in place."),
  modpack_sync_platform_unsupported: withDetail({ platform: "text" }, ({ platform }) => `Modpacks from ${platform} can't be updated in place yet.`, "Modpacks from this platform can't be updated in place yet."),
  modpack_sync_isolation_off: withDetail(
    { id: "text" },
    ({ id }) => `Version isolation is off for “${id}”. Updating in place would change files shared with other instances, so it was stopped.`,
    "This modpack requires version isolation to be turned on.",
  ),
  modpack_sync_alias: withDetail(
    { path: "text" },
    ({ path }) => `${path} is a directory junction or symbolic link. The in-place update was stopped, and no files were changed.`,
    "The instance contains a directory junction or symbolic link. The in-place update was stopped, and no files were changed.",
  ),
  modpack_sync_protected_path: "The modpack tries to write to a protected location (worlds, screenshots, logs, or the instance's own version files), so it was refused.",
  modpack_sync_pending: withDetail(
    { id: "text" },
    ({ id }) => `The last modpack operation of “${id}” didn't finish. Continue it from the modpack card on the instance page, or revert to the version before the interruption.`,
    "The last modpack operation of the instance didn't finish. Continue it from the modpack card on the instance page, or revert to the version before the interruption.",
  ),
  modpack_sync_plan_changed: "The content to update is different from what was confirmed. Review it again before confirming.",
  modpack_sync_unverified: "Some information about the modpack couldn't be verified, so it won't be updated this time.",
  modpack_sync_version_mismatch: withDetail({ version_id: "text", project_id: "text" }, ({ version_id, project_id }) => `Version ${version_id} doesn't belong to project ${project_id}.`, "The version doesn't belong to this modpack."),
  modpack_sync_version_unavailable: withDetail({ version_id: "text" }, ({ version_id }) => `Version ${version_id} isn't available on the platform.`, "This version isn't available on the platform."),
  modpack_sync_pack_mismatch: withDetail(
    { expected: "text", actual: "text" },
    ({ expected, actual }) => `The downloaded modpack doesn't match the checksum given by the platform (expected ${expected}, got ${actual}).`,
    "The downloaded modpack doesn't match the checksum given by the platform.",
  ),
  modpack_sync_backfill_unavailable: withDetail(
    { version_id: "text" },
    ({ version_id }) => `The version originally imported (${version_id}) is no longer available on the platform, so the instance can't be updated in place. The modpack can be imported again as a new instance.`,
    "The version originally imported is no longer available on the platform, so the instance can't be updated in place. The modpack can be imported again as a new instance.",
  ),
  modpack_sync_no_backup: "There's no previous version to go back to.",
  modpack_sync_rollback_unlisted: "The previous version is no longer in the platform's version list. Going back to it requires confirmation.",
  modpack_sync_disk_space: noSpace("the drive"),
  modpack_sync_nothing_pending: withDetail({ id: "text" }, ({ id }) => `“${id}” has no unfinished update.`, "The instance has no unfinished update."),
  modpack_sync_adopt_unavailable:
    "The selected config files couldn't be taken from the current version of the modpack. Reopen the update history and select them again, or update the modpack first.",
  // 带着 detail 时 state/errors 先按同一张表写好了
  pack_file_unavailable: (detail) => fileUnavailableText(String(detail.state)),
  pack_link_invalid: withDetail({ url: "text" }, ({ url }) => `${url} isn't a modpack link that can be recognized.`, "The modpack link couldn't be recognized."),
  pack_hash_mismatch: withDetail(
    { expected: "text", actual: "text" },
    ({ expected, actual }) => `The modpack doesn't match the modpack hash in the link (expected one that starts with ${expected}, got ${actual}).`,
    "The modpack doesn't match the modpack hash in the link.",
  ),
  pack_updates_suspended: byKind(
    "scope",
    {
      auto: "Automatic modpack updates are currently paused.",
      apply: "All modpack updates are currently paused.",
      source: byKind(
        "platform",
        { modrinth: "Updates of Modrinth modpacks are currently paused.", curseforge: "Updates of CurseForge modpacks are currently paused." },
        "Updates of modpacks from this source are currently paused.",
      ),
    },
    "Modpack updates are currently paused.",
  ),
  pack_preview_stale: withDetail({ id: "text" }, ({ id }) => `The automatic update preview of “${id}” is out of date. Confirm it again.`, "The automatic update preview is out of date. Confirm it again."),
  pack_revoked: byKind(
    "scope",
    {
      project: withDetail({ id: "text" }, ({ id }) => `The modpack linked to “${id}” has been revoked entirely.`, "This modpack has been revoked entirely."),
      version: withDetail({ id: "text" }, ({ id }) => `The modpack version linked to “${id}” has been revoked.`, "This modpack version has been revoked."),
      file: withDetail({ id: "text" }, ({ id }) => `The modpack linked to “${id}” contains a file that has been revoked.`, "This modpack contains a file that has been revoked."),
      signer: withDetail({ id: "text" }, ({ id }) => `The signing key of the modpack linked to “${id}” has been revoked.`, "The signing key of this modpack has been revoked."),
    },
    "This modpack has been revoked.",
  ),

  // ---------------------------------------------------------------- 自托管的签名整合包
  signed_link_invalid: "The subscription link isn't valid. Please ask the server owner for the full link.",
  signed_manifest_unreachable: withDetail({ url: "text" }, ({ url }) => `Couldn't get the modpack manifest from ${url}.`, "Couldn't get the modpack manifest."),
  // 带得出种类的只有发布时服主自己填的、选的内容；玩家这边收到的清单坏了，reason 是中文的技术细节
  signed_manifest_invalid: byKind(
    "reason",
    {
      text_length: byKind(
        "field",
        { pack_name: withDetail({ max: "number" }, ({ max }) => `The modpack name must be between 1 and ${max} characters long.`, SIGNED_MANIFEST_INVALID) },
        SIGNED_MANIFEST_INVALID,
      ),
      control_char: byKind(
        "field",
        {
          pack_name: withDetail({ text: "text" }, ({ text }) => `The modpack name “${text}” contains a tab or another control character. Remove it and try again.`, SIGNED_MANIFEST_INVALID),
          group_name: withDetail({ text: "text" }, ({ text }) => `The group name “${text}” contains a tab or another control character. Remove it and try again.`, SIGNED_MANIFEST_INVALID),
          server_name: withDetail({ text: "text" }, ({ text }) => `The server name “${text}” contains a tab or another control character. Remove it and try again.`, SIGNED_MANIFEST_INVALID),
        },
        SIGNED_MANIFEST_INVALID,
      ),
      valid_days: withDetail({ max: "number" }, ({ max }) => `The number of valid days must be between 1 and ${max}.`, SIGNED_MANIFEST_INVALID),
      server_address: withDetail({ address: "text" }, ({ address }) => `“${address}” isn't a valid server address. Check the host and the port.`, SIGNED_MANIFEST_INVALID),
      file_too_large: withDetail(
        { path: "text", size: "number", max: "number" },
        ({ path, size, max }) => `${path} is too large to publish. It's ${formatBytes(size)}, and the limit is ${formatBytes(max)}.`,
        SIGNED_MANIFEST_INVALID,
      ),
      file_changed: withDetail(
        { path: "text" },
        ({ path }) => `${path} changed during publishing, so publishing was stopped. Make sure no other program is using the file, then try again.`,
        SIGNED_MANIFEST_INVALID,
      ),
    },
    SIGNED_MANIFEST_INVALID,
  ),
  signed_needs_newer_launcher: `This modpack requires a newer version of ${APP_NAME_EN}. Update ${APP_NAME_EN} first.`,
  signed_signature_invalid: "The modpack manifest failed signature verification, so it wasn't applied.",
  signed_unknown_signer: withDetail({ key_id: "text" }, ({ key_id }) => `The modpack manifest was signed by an unknown signer (key ID ${key_id}).`, "The modpack manifest was signed by an unknown signer."),
  signed_signer_revoked: "The signing key of this modpack has been revoked.",
  signed_preview_stale: "The subscription preview is out of date. Confirm it again.",
  signed_host_refused: "The address points to a host that isn't allowed, so nothing was downloaded from it.",
  signed_not_subscribed: withDetail({ id: "text" }, ({ id }) => `“${id}” isn't subscribed to a self-hosted modpack.`, "The instance isn't subscribed to a self-hosted modpack."),
  signed_restricted_files_disabled: withDetail(
    { count: "number" },
    ({ count }) => `The modpack has ${count} ${count === 1 ? "file whose author doesn't" : "files whose authors don't"} allow launchers to download ${count === 1 ? "it" : "them"}. To sync it, turn on “Download restricted CurseForge files automatically” in Settings > ${SETTINGS_SECTION_LABEL.download}, then try again.`,
    `The modpack has files whose authors don't allow launchers to download them. To sync it, turn on “Download restricted CurseForge files automatically” in Settings > ${SETTINGS_SECTION_LABEL.download}, then try again.`,
  ),
  signed_http_only_downloads: withDetail(
    { path: "text" },
    ({ path }) => `The modpack manifest uses HTTPS, but “${path}” is only available from an unencrypted HTTP address. An HTTPS subscription never downloads files without encryption. Please ask the server owner to switch to HTTPS addresses.`,
    "The modpack manifest uses HTTPS, but some files are only available from unencrypted HTTP addresses. An HTTPS subscription never downloads files without encryption. Please ask the server owner to switch to HTTPS addresses.",
  ),
  publisher_passphrase_wrong: "The passphrase of the private key is incorrect.",
  publisher_backup_required: "The signing key hasn't been exported to a backup file yet, so the modpack can't be published.",
  publisher_backup_invalid: "The signing key backup file can't be read. Make sure the selected file is complete.",
  publisher_key_mismatch: "The key in the backup file doesn't match the signer of the current manifest.",
  publisher_exists: withDetail({ pack_id: "text" }, ({ pack_id }) => `This computer already has a signing key for the modpack ID “${pack_id}”.`, "This computer already has a signing key for this modpack ID."),
  publisher_epoch_exhausted: "The signing key has been replaced the maximum number of times and can't be replaced again.",
  publisher_key_failed: "The signing key couldn't be generated or used.",
  publisher_signer_corrupt: "The signing private key saved on this computer is damaged.",
  publish_destination_not_empty: withDetail({ path: "text" }, ({ path }) => `The publish folder ${path} isn't empty.`, "The publish folder isn't empty."),

  // ---------------------------------------------------------------- 崩溃排查
  bisect_unsupported: byKind(
    "reason",
    {
      no_loader: withDetail({ id: "text" }, ({ id }) => `“${id}” has no loader installed, so there are no mods to test.`, "The instance has no loader installed, so there are no mods to test."),
      no_enabled_mods: withDetail({ id: "text" }, ({ id }) => `“${id}” has no enabled mods to test.`, "The instance has no enabled mods to test."),
    },
    "The instance can't be tested to find the problem mod.",
  ),
  bisect_no_space: withDetail(
    { path: "text", needed: "number", available: "number" },
    ({ path, needed, available }) => `Not enough disk space: the test needs to copy about ${formatBytes(needed)}, but the drive that contains ${path} only has ${formatBytes(available)} free.`,
    "There isn't enough disk space to copy the instance for the test.",
  ),
  bisect_busy: withDetail(
    { version_id: "text" },
    ({ version_id }) => `“${version_id}” is already being tested to find its problem mod. Only one test can run at a time.`,
    "An instance is already being tested to find its problem mod. Only one test can run at a time.",
  ),

  // ---------------------------------------------------------------- 更新
  updater_unsupported: byKind(
    "reason",
    {
      debug_build: `Development builds of ${APP_NAME_EN} can't update themselves.`,
      missing_pubkey: `This build has no public key for verifying updates, ${UPDATES_OFF}.`,
      signed_version_not_required: `This build doesn't require update signatures to include a version number and can't stop an update from being swapped for an older version, ${UPDATES_OFF}.`,
      downgrades_allowed: `This build allows updates to versions that aren't newer and can't stop an update from being swapped for an older version, ${UPDATES_OFF}.`,
      unknown_channel: `This version number doesn't belong to any update channel, ${UPDATES_OFF}.`,
      pubkey_mismatch: `The public key for verifying updates doesn't match the channel of this build, ${UPDATES_OFF}.`,
    },
    `This build of ${APP_NAME_EN} can't update itself.`,
  ),
  update_check_failed: byKind(
    "network",
    unreachable("the update server"),
    withDetail({ status: "number" }, ({ status }) => `The update server returned an unexpected status (HTTP ${status}).`, "The update server didn't return a usable update manifest."),
  ),
  update_not_available: "There's no version to update or switch to, or the available version has changed. Check for updates again.",
  update_download_failed: byKind("network", unreachable("the update server"), "The update couldn't be downloaded from any source."),
  update_signature_invalid: "The update package failed verification, so it was discarded.",
  update_not_ready: "The update hasn't finished downloading, or the downloaded package can't be installed over the current version.",
  update_install_failed: "The update installer couldn't be started.",
  update_busy: "An update is already being downloaded or installed. Wait for it to finish.",
  update_superseded: "The update channel was changed in the meantime, so this result was discarded.",
  update_source_stale: withDetail(
    { seen: "text" },
    ({ seen }) => `The versions returned by the update source are older than ${seen}, which this computer has already seen. ${SOURCE_BEHIND}`,
    `The versions returned by the update source are older than one this computer has already seen. ${SOURCE_BEHIND}`,
  ),
  update_data_too_new: withDetail(
    { version: "text" },
    ({ version }) => `${version} can't read the existing data on this computer, so it wasn't installed.`,
    "That version can't read the existing data on this computer, so it wasn't installed.",
  ),
  update_below_floor: `The version on the target channel is older than the minimum this build allows, or than one this computer has already seen. ${SOURCE_BEHIND}`,
  update_switch_target_unsupported: withDetail(
    { version: "text" },
    ({ version }) => `${version} can't be installed by switching channels directly.`,
    "That version can't be installed by switching channels directly.",
  ),

  // ---------------------------------------------------------------- 插件
  plugin_unavailable: "This build doesn't include the plugin system.",
  plugin_system_disabled: "The plugin system is off.",
  plugin_runtime_off: "The plugin runtime has been disabled remotely.",
  plugin_developer_mode_required: "Developer mode needs to be turned on first.",
  plugin_not_found: withDetail({ id: "text" }, ({ id }) => `The plugin ${id} isn't installed.`, "The plugin isn't installed."),
  plugin_disabled: withDetail({ id: "text" }, ({ id }) => `The plugin ${id} is disabled.`, "The plugin is disabled."),
  plugin_permission_denied: withDetail({ id: "text", permission: "text" }, ({ id, permission }) => `The plugin ${id} doesn't have the ${permission} permission.`, "The plugin doesn't have this permission."),
  plugin_package_invalid: "The plugin package isn't valid.",
  plugin_signature_invalid: "The signature of the plugin or the plugin index isn't valid.",
  plugin_publisher_changed: withDetail({ id: "text" }, ({ id }) => `The publisher key of the plugin ${id} doesn't match the installed version.`, "The publisher key of the plugin doesn't match the installed version."),
  plugin_needs_newer_launcher: `The plugin requires a newer version of ${APP_NAME_EN}.`,
  plugin_revoked: withDetail({ id: "text" }, ({ id }) => `The plugin ${id} has been withdrawn.`, "The plugin has been withdrawn."),
  plugin_call_failed: byKind(
    "failure",
    {
      timeout: "The plugin took too long to respond.",
      memory: "The plugin exceeded its memory limit.",
      exception: "The plugin ran into an error.",
      crashed: "The plugin stopped unexpectedly.",
      cancelled: "The plugin call was canceled.",
    },
    "The plugin call failed.",
  ),
  plugin_invalid_view: withDetail({ id: "text" }, ({ id }) => `The interface provided by the plugin ${id} isn't valid.`, "The interface provided by the plugin isn't valid."),
  plugin_index_unavailable: "The plugin index isn't available.",

  // ---------------------------------------------------------------- 账户与登录
  Base: "A file or the network component couldn't be used while processing the account.",
  Http: byKind("network", unreachable("the account service"), "The request to the account service failed."),
  Parse: "The response of the account service couldn't be parsed.",
  Response: "The account service returned an unexpected response.",
  DeviceCodeExpired: "The code has expired. Start signing in again.",
  AuthorizationDeclined: "The sign-in was declined.",
  OAuth: withDetail({ error: "text", description: "text" }, ({ error, description }) => `Microsoft sign-in failed: ${error} - ${description}`, "Microsoft sign-in failed."),
  XstsBanned: withDetail({ xerr: "number" }, ({ xerr }) => `This Xbox account has been banned, so it can't be used to sign in (XErr ${xerr}).`, "This Xbox account has been banned, so it can't be used to sign in."),
  XstsNoXboxAccount: withDetail(
    { xerr: "number" },
    ({ xerr }) => `This Microsoft account doesn't have an Xbox profile yet. Please sign in to Xbox once in a browser first (XErr ${xerr}).`,
    "This Microsoft account doesn't have an Xbox profile yet. Please sign in to Xbox once in a browser first.",
  ),
  XstsRegionUnavailable: withDetail({ xerr: "number" }, ({ xerr }) => `Xbox Live isn't available in the country or region of this account (XErr ${xerr}).`, "Xbox Live isn't available in the country or region of this account."),
  XstsAdultVerificationRequired: withDetail({ xerr: "number" }, ({ xerr }) => `This account needs to complete adult verification before it can be used (XErr ${xerr}).`, "This account needs to complete adult verification before it can be used."),
  XstsChildAccount: withDetail(
    { xerr: "number" },
    ({ xerr }) => `This is a child account. Please have the family group organizer add it to the family group first (XErr ${xerr}).`,
    "This is a child account. Please have the family group organizer add it to the family group first.",
  ),
  XstsUnknown: withDetail({ xerr: "number" }, ({ xerr }) => `Xbox authorization failed with an unrecognized error (XErr ${xerr}).`, "Xbox authorization failed with an unrecognized error."),
  MinecraftProfileNotFound: "This account doesn't own Minecraft, or its game profile hasn't been created yet.",
  ReloginRequired: "The sign-in has expired. Sign in again.",
  ServiceUnavailable: withDetail({ status: "number" }, ({ status }) => `The sign-in service is temporarily unavailable (HTTP ${status}).`, "The sign-in service is temporarily unavailable."),
  AppNotApproved: APP_NOT_APPROVED,
  MsaClientIdMissing: CLIENT_ID_MISSING,
  InvalidUsername: "This offline username can't be used. It must be 1 to 16 characters long and can't contain double quotes.",
  Yggdrasil: withDetail({ error_message: "text" }, ({ error_message }) => `The authentication server rejected the request: ${error_message}`, "The authentication server rejected the request."),
  AccountNotFound: withDetail({ uuid: "text" }, ({ uuid }) => `The account ${uuid} doesn't exist.`, "The account doesn't exist."),
  CredentialSerialize: "The sign-in credentials couldn't be prepared for saving.",
  CredentialDeserialize: "The sign-in credentials can't be read. The credentials file may be damaged.",
  Dpapi: "Windows couldn't encrypt or decrypt the sign-in credentials (DPAPI).",
  YggdrasilNoProfile: "This account has no game profile yet. Please create one on the website of the authentication server first.",
  NotYggdrasilServer: withDetail({ url: "text" }, ({ url }) => `${url} isn't an authentication server for authlib-injector.`, "This address isn't an authentication server for authlib-injector."),
  OfflineStoreSerialize: "The offline accounts couldn't be prepared for saving.",
  OfflineStoreDeserialize: withDetail({ path: "text" }, ({ path }) => `The offline account file ${path} can't be parsed. It may be damaged.`, "The offline account file can't be parsed. It may be damaged."),
  RateLimited: withDetail(
    { retry_after: "number" },
    ({ retry_after }) => `Too many requests. The server is refusing them for now. Try again in ${retry_after} ${retry_after === 1 ? "second" : "seconds"}.`,
    "Too many requests. The server is refusing them for now. Try again later.",
  ),
  TextureRejected: withDetail({ status: "number", error_message: "text" }, ({ status, error_message }) => `The skin service rejected the change (HTTP ${status}): ${error_message}`, "The skin service rejected the change."),
  TextureUploadNotAllowed: byKind(
    "texture",
    { skin: `The authentication server doesn't allow uploading skins from ${APP_NAME_EN}.`, cape: `The authentication server doesn't allow uploading capes from ${APP_NAME_EN}.` },
    `The authentication server doesn't allow uploading skins or capes from ${APP_NAME_EN}.`,
  ),
} satisfies Readonly<Record<string, ErrorText>>;

/** 码表里没有的码，例如早先版本写进任务日志的。 */
export const unrecognizedError = (code: string) => `An error occurred (${code}).`;

/** 批量动作里一项文件读写失败的原因，按原因链里的 Windows 错误码挑；路径逐项不同，不写进来。 */
export const FILE_FAILURE_TEXT = {
  notFound: "The file no longer exists.",
  denied: "Access to the file was denied.",
  inUse: "The file is in use by another program.",
  diskFull: "There isn't enough disk space.",
  other: "The file couldn't be read or changed.",
} as const;

/** 启动时文件没备齐、进程起不来的原因，接在失败卡的正文里，句尾不加句号。 */
export const LAUNCH_CAUSE_TEXT = {
  client_jar_missing: "The client jar is missing, and no download address is given for it",
  request: ({ url }) => `The request to ${url} failed`,
  status: ({ url, status }) => `The server returned HTTP ${status} for ${url}`,
  incomplete: ({ url, expected, actual }) => `The download of ${url} was cut short (${actual} of ${expected} bytes received)`,
  size_mismatch: ({ url, expected, actual }) => `The file from ${url} has the wrong size (expected ${expected} bytes, got ${actual})`,
  checksum: ({ algorithm, expected, actual }) => `A file failed its ${algorithm} verification (expected ${expected}, got ${actual})`,
  io: ({ path }) => `Couldn't read or write ${path}`,
  archive: ({ path }) => `Couldn't read the archive ${path}`,
  unsafe_path: ({ path }) => `The path ${path} leads outside the game directory, so nothing was written there`,
  java_list: ({ major }) => `Couldn't get the list of files for Java ${major}`,
  java_unusable: ({ major }) => `The newly downloaded Java ${major} can't run`,
  authlib_info: ({ url }) => `Couldn't parse the authlib-injector build information from ${url}`,
  authlib_checksum: "The downloaded authlib-injector failed its checksum verification",
  spawn: ({ program, error }) => `Couldn't start ${program}: ${error}`,
  other: "See the full log for the cause",
} satisfies LaunchCauseText;
