// 英文界面上后端错误的正文：参数写进句子，参数不全时退到笼统的一句，后端给的中文原因不露出来。
import { describe, expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { backendErrorText, fileFailureText, launchCauseText } from "./backend-errors";
import { BACKEND_ERROR_TEXT } from "./backend-errors.en-US";
import { SETTINGS_SECTION_LABEL } from "./common";
import { DOWNLOAD_COPY, JAVA_COPY } from "../pages/settings/copy";

/** message 一律给中文：译文里不能出现它。 */
const text = (code: string, detail?: unknown) => backendErrorText({ code, message: "后端原文", detail });

/** 句子取自别的文案模块的码，由那个模块自己的译表管。 */
const FROM_OTHER_COPY = ["pack_file_unavailable"];
const CODES = Object.keys(BACKEND_ERROR_TEXT).filter((code) => !FROM_OTHER_COPY.includes(code));

describe("每个错误码都有能用的英文", () => {
  it.each(CODES)("%s：不带 detail 时是一句完整的话，没有中文与全角标点，也没有漏填的参数", (code) => {
    const sentence = text(code);
    expect(sentence).toMatch(/^[A-Z].*[.)]$/);
    expect(sentence).not.toMatch(/[\u3000-\u9fff\uff00-\uffef]|undefined|null|\[object/);
  });

  it("码表里没有的码（早先版本写进任务日志的）：带上码，不露出中文原文", () => {
    expect(text("retired_code")).toBe("An error occurred (retired_code).");
    expect(text("toString")).toBe("An error occurred (toString).");
  });
});

describe("detail 里的参数写进句子", () => {
  it("路径、网址、状态码、实例名", () => {
    expect(text("io", { path: "D:/mods/a.jar", causes: ["拒绝访问。 (os error 5)"] })).toBe("Couldn't read or write D:/mods/a.jar.");
    expect(text("open_failed", { url: "https://petalfall.org" })).toBe("Couldn't open https://petalfall.org.");
    expect(text("download_failed", { status: 503 })).toBe("The download failed. The server returned HTTP 503.");
    expect(text("instance_busy", { id: "Fabric 1.21", activity: "running" })).toBe("“Fabric 1.21” is running. Try again later.");
    expect(text("XstsChildAccount", { xerr: 2148916238 })).toBe("This is a child account. Please have the family group organizer add it to the family group first (XErr 2148916238).");
  });

  it("实例写不成整合包：同一句既单独显示，也接在「无法发布」后面", () => {
    expect(text("modpack_export_unsupported", { id: "a", reason: "version_unknown" })).toBe("This instance can't be made into a modpack because its game version couldn't be recognized.");
    expect(text("modpack_export_unsupported", { id: "a", reason: "loader_unsupported", loader: "OptiFine" })).toBe("The modpack format doesn't support OptiFine. Only Fabric, Quilt, Forge, and NeoForge are supported.");
  });

  it("网络层的失败先说连不上还是等不到，不看别的参数", () => {
    expect(text("download_failed", { status: 503, network: "timeout" })).toBe("Timed out while waiting for the download source.");
    expect(text("network_failed", { url: "https://x.test/feed", network: "connect" })).toBe("Couldn't connect to https://x.test/feed.");
    expect(text("Http", { network: "connect" })).toBe("Couldn't connect to the account service.");
  });

  it("参数缺了或类型不对：退到笼统的一句，不写出 undefined", () => {
    expect(text("io", { path: 3 })).toBe("A file or folder couldn't be read or written.");
    expect(text("io", "读不懂")).toBe("A file or folder couldn't be read or written.");
    expect(text("RateLimited", { retry_after: null })).toBe("Too many requests. The server is refusing them for now. Try again later.");
    expect(text("instance_has_dependents", { id: "1.21", dependents: [] })).toBe("The instance can't be renamed or deleted because other instances depend on it.");
  });

  it("数量分单复数", () => {
    expect(text("files_failed", { count: 1 })).toBe("1 file couldn't be downloaded.");
    expect(text("files_failed", { count: 4 })).toBe("4 files couldn't be downloaded.");
    expect(text("RateLimited", { retry_after: 1 })).toContain("in 1 second.");
    expect(text("RateLimited", { retry_after: 90 })).toContain("in 90 seconds.");
    expect(text("signed_restricted_files_disabled", { count: 1 })).toContain("1 file whose author doesn't allow launchers to download it.");
  });

  it("点名的开关与设置页逐字一致", () => {
    expect(text("signed_restricted_files_disabled", { count: 3 })).toContain(`turn on “${DOWNLOAD_COPY.restricted}” in Settings > ${SETTINGS_SECTION_LABEL.download}`);
    expect(text("java_missing", { major: 21 })).toContain(`“${JAVA_COPY.autoDownload}” is off in Settings > ${SETTINGS_SECTION_LABEL.java}`);
  });

  it("点名最多三个，其余写个数", () => {
    const dependents = (names: string[]) => text("instance_has_dependents", { id: "1.21", dependents: names });
    expect(dependents(["A"])).toBe("“1.21” can't be renamed or deleted because other instances depend on it: “A”.");
    expect(dependents(["A", "B", "C"])).toContain(": “A”, “B”, and “C”.");
    expect(dependents(["A", "B", "C", "D"])).toContain(": “A”, “B”, “C”, and 1 other.");
    expect(dependents(["A", "B", "C", "D", "E"])).toContain(": “A”, “B”, “C”, and 2 others.");
    expect(text("distribution_blocked", { files: [{ file_name: "a.jar" }, { file_name: "b.jar" }] })).toContain("CurseForge website: “a.jar” and “b.jar”.");
    expect(text("pack_folder_is_pool", { instances: ["A", "B"], kind: "resource_pack" })).toContain("The resource pack folder of “A” and “B” is the shared pool itself.");
  });
});

describe("同一个码下的几种情形", () => {
  it("按原因码、种类分句", () => {
    expect(text("busy", { reason: "loading", phase: "loading", version_id: "1.21" })).toBe("“1.21” is starting. Other instances can be started after it finishes loading.");
    expect(text("busy", { reason: "working_dir", phase: "running", version_id: "1.21" })).toBe(
      "“1.21” is running. It uses the same game folder as this instance. To run both at the same time, turn on version isolation for one of them.",
    );
    expect(text("invalid_argument", { reason: "bad_size", width: 100, height: 64 })).toBe("The image is 100 × 64 pixels, which isn't a supported size.");
    expect(text("install_failed", { stage: "metadata", causes: ["HTTP 503"] })).toBe("The download source didn't return a usable response.");
    expect(text("install_failed", { stage: "metadata", network: "timeout" })).toBe("Timed out while waiting for the download source.");
    expect(text("invalid_argument", { field: "pins", reason: "not_found", id: "ghost" })).toContain("One of the values provided can't be used.");
    expect(text("pack_updates_suspended", { scope: "source", platform: "modrinth" })).toBe("Updates of Modrinth modpacks are currently paused.");
    expect(text("TextureUploadNotAllowed", { texture: "cape" })).toBe(`The authentication server doesn't allow uploading capes from ${APP_NAME_EN}.`);
  });

  it("备份或导出存档时有打不进包的项：说是哪一项、为什么，不说备份坏了", () => {
    expect(text("world_entry_unpackable", { path: "D:/saves/w", entry: "link", rule: "symlink" })).toBe("D:/saves/w contains a symbolic link, which can't be packed: link.");
    expect(text("world_entry_unpackable", { path: "D:/saves/w", entry: "data/x\u{FFFD}y", rule: "not_unicode" })).toBe(
      "D:/saves/w contains an item whose name isn't valid Unicode, so it can't be packed: data/x\u{FFFD}y.",
    );
    expect(text("world_entry_unpackable", { path: "D:/saves/w", rule: "symlink" })).toBe("The world contains an item that can't be packed.");
  });

  it("CurseForge 拒绝下载密钥：带不带状态码都与任务失败原因同一说法，不让玩家去设环境变量", () => {
    const sentence = `Couldn't connect to CurseForge. Updating ${APP_NAME_EN} may fix this.`;
    expect(text("curseforge_key_rejected", { realm: "curseforge", url: "https://edge.forgecdn.net/files/1/2/a.jar", status: 401 })).toBe(sentence);
    expect(text("curseforge_key_rejected")).toBe(sentence);
  });

  it("OptiFine 装不上时按原因写出是哪一种", () => {
    expect(text("install_failed", { reason: "optifine_build_not_found", mc_version: "1.20.1", edition: "HD_U_I6" })).toBe("OptiFine HD_U_I6 for Minecraft 1.20.1 wasn't found.");
    expect(text("install_failed", { reason: "optifine_loader_unsupported", loader: "Fabric" })).toBe("OptiFine can't be installed with Fabric. It can only be installed on its own, or with Forge or NeoForge.");
    expect(text("install_failed", { reason: "optifine_loader_incompatible", edition: "HD_U_K3", loader: "NeoForge", loader_version: "26.3.0.118" })).toBe("OptiFine HD_U_K3 doesn't support NeoForge 26.3.0.118.");
    expect(text("install_failed", { reason: "optifine_jar_mismatch", expected: "OptiFine_1.20.1_HD_U_I6", found: "OptiFine_1.20.1_HD_U_I5" })).toBe(
      "The OptiFine file doesn't match the selected version. Expected OptiFine_1.20.1_HD_U_I6, but found OptiFine_1.20.1_HD_U_I5.",
    );
    expect(text("install_failed", { reason: "optifine_jar_mismatch", expected: "OptiFine_1.20.1_HD_U_I6", found: null })).toBe(
      "The OptiFine file doesn't match the selected version. Expected OptiFine_1.20.1_HD_U_I6, but the version in the file couldn't be read.",
    );
    expect(text("install_failed", { reason: "optifine_patch_failed", exit_code: 1, causes: ["处理器无任何输出"] })).toBe("The OptiFine patcher failed (exit code 1).");
    expect(text("install_failed", { reason: "optifine_patch_failed", exit_code: null })).toBe("The OptiFine patcher failed.");
  });

  it.each([
    [{ field: "ui_scale", reason: "scale_too_large", percent: 150 }, "The display doesn't have enough room to show the interface at 150%. Choose a smaller scale."],
    [{ field: "url", reason: "bad_auth_server", url: "ftp://x" }, "“ftp://x” isn't a valid web address."],
    [
      { field: "proxyHost", reason: "bad_proxy_host", host: "127.0.0.1:7890" },
      "“127.0.0.1:7890” isn't a valid proxy host. Enter only a host name or an IP address, and enter the port separately.",
    ],
    [{ field: "proxyPort", reason: "bad_proxy_port", port: 0 }, "The proxy port must be between 1 and 65535, not 0."],
    [{ reason: "proxy_incomplete" }, "Enter both the host and the port of the proxy."],
    [{ reason: "bad_proxy_address", url: "http://a%b:80" }, "“http://a%b:80” isn't a valid proxy address. Check the host and the port."],
    [{ field: "defaultJava", reason: "java_missing", path: "D:/jdk/bin/java.exe" }, "D:/jdk/bin/java.exe no longer exists. Choose another Java."],
    [{ field: "world", reason: "world_missing", world: "w1" }, "The world “w1” doesn't exist."],
    [{ field: "started_at", reason: "launch_log_missing" }, "The log of this launch is no longer kept."],
    [{ field: "path", reason: "not_launcher_output" }, `Only files created by ${APP_NAME_EN} can be shown in their folder. The file may have been moved or deleted.`],
    [{ field: "dest", reason: "dest_parent_missing" }, "The folder to export to doesn't exist."],
    [{ field: "dest", reason: "dest_inside_world" }, "A world can't be exported into its own folder. Choose another location."],
    [{ field: "accountUuid", reason: "expired", uuid: "u" }, "The sign-in has expired. Sign in again before changing the skin or cape."],
    [{ reason: "plugin_preview_expired" }, "The installation preview has expired. Choose the plugin again."],
    [{ reason: "plugin_changed", id: "clock-plus" }, "The plugin clock-plus was just changed. Try again."],
    [{ field: "name", rule: "too_long", name: "a".repeat(33) }, "Names can have up to 32 characters"],
    [{ field: "name", rule: "unreadable", name: "한글", char: "한" }, "Java can't read “한” on this computer. Use a different character"],
    [{ field: "pack_name", rule: "too_long", max: 64 }, "The modpack name can have up to 64 characters."],
    [{ field: "version", rule: "empty" }, "Enter a version number."],
    [{ field: "summary", rule: "too_long", max: 256 }, "The summary can have up to 256 characters."],
    [{ field: "destination", rule: "relative" }, "The output location must be a full path, starting with the drive letter."],
  ])("填的、选的用不了时说清是哪一种：%o", (detail, sentence) => {
    expect(text("invalid_argument", detail)).toBe(sentence);
  });

  it.each([
    [{ reason: "not_jar", file_name: "sodium.zip" }, "sodium.zip isn't a .jar file."],
    [{ reason: "unusable_name", file_name: "a:b.jar" }, "“a:b.jar” isn't a file name that can be used in the mods folder."],
    [{ reason: "not_file", file_name: "folder.jar" }, "folder.jar isn't a file."],
    [{ reason: "empty", file_name: "sodium.jar" }, "sodium.jar is an empty file."],
    [{ reason: "name_taken", file_name: "sodium.jar" }, "The mods folder already has sodium.jar. Remove that file before adding this one."],
    [{ reason: "mod_installed", existing: "sodium-0.6.jar" }, "The instance already has the same mod (sodium-0.6.jar). Remove that mod before adding this one."],
  ])("本地 jar 加不进实例时说清是哪一种：%o", (detail, sentence) => {
    expect(text("local_mod_refused", { path: "D:/下载/a.jar", ...detail })).toBe(sentence);
  });

  it.each([
    [{ reason: "text_length", field: "pack_name", max: 64 }, "The modpack name must be between 1 and 64 characters long."],
    [{ reason: "control_char", field: "group_name", text: "Shaders\tHD" }, "The group name “Shaders\tHD” contains a tab or another control character. Remove it and try again."],
    [{ reason: "valid_days", max: 3650 }, "The number of valid days must be between 1 and 3650."],
    [{ reason: "server_address", address: "mc.example.org:99999" }, "“mc.example.org:99999” isn't a valid server address. Check the host and the port."],
    [{ reason: "file_too_large", path: "resourcepacks/big.zip", size: 5 * 1024 ** 3, max: 4 * 1024 ** 3 }, "resourcepacks/big.zip is too large to publish. It's 5.0 GB, and the limit is 4.0 GB."],
    [{ reason: "file_changed", path: "D:/mc/config/a.toml" }, "D:/mc/config/a.toml changed during publishing, so publishing was stopped. Make sure no other program is using the file, then try again."],
    [{ reason: "缺少 format" }, "The modpack manifest isn't valid, so it can't be applied."],
  ])("发布时清单不合规，服主能改的说清是哪一项：%o", (detail, sentence) => {
    expect(text("signed_manifest_invalid", detail)).toBe(sentence);
  });

  it("移动、复制、升级的拦截项取自 detail.blocker", () => {
    expect(text("instance_move_blocked", { id: "1.21", blocker: { kind: "insufficient_space", needed: 3 * 1024 ** 3, available: 1024 ** 3 } })).toBe("Not enough space on the target drive: 3.0 GB needed, 1.0 GB free.");
    expect(text("instance_clone_blocked", { id: "1.21", blocker: { kind: "not_ready", reason: "版本 JSON 缺失" } })).toBe("The instance can't be duplicated: it needs to be repaired first.");
    expect(text("instance_upgrade_blocked", { id: "1.21", blocker: { kind: "external_loader", name: "OptiFine" } })).toBe(
      "The instance can't be upgraded: it has OptiFine installed, and only Fabric, Quilt, Forge, and NeoForge are supported.",
    );
  });

  it("instance_failed 的三种 detail 与其余的读写失败", () => {
    expect(text("instance_failed", { id: "生存", revert: "文件被占用" })).toBe("The upgrade of “生存” didn't finish, and the instance couldn't be fully returned to its previous state.");
    expect(text("instance_failed", { id: "生存", reason: "版本 JSON 缺失" })).toBe("The version files of “生存” are missing or damaged, so it can't be used.");
    expect(text("instance_failed", { path: "D:/versions/1.21", reason: "系统拒绝" })).toBe("Couldn't move D:/versions/1.21 to the Recycle Bin.");
    expect(text("instance_failed", { causes: ["拒绝访问"] })).toBe("The files of the instance couldn't be read or written.");
  });

  it("modpack_base_occupied：有没有版本以它为基础，出路不同", () => {
    expect(text("modpack_base_occupied", { id: "1.20.1", inherited_by: [] })).toContain("Rename that version before importing.");
    expect(text("modpack_base_occupied", { id: "1.20.1", inherited_by: ["旧包"] })).toContain("other versions are based on it: “旧包”. To import this modpack, move or delete those versions first.");
  });
});

describe("启动失败的原因", () => {
  it("按种类写英文，不带后端的中文原文", () => {
    const message = "后端原文";
    expect(launchCauseText({ kind: "status", message, url: "https://a/a.jar", status: 404 })).toBe("The server returned HTTP 404 for https://a/a.jar");
    expect(launchCauseText({ kind: "incomplete", message, url: "https://a/a.jar", expected: 2048, actual: 100 })).toBe("The download of https://a/a.jar was cut short (100 of 2048 bytes received)");
    expect(launchCauseText({ kind: "spawn", message, program: "C:/jdk/bin/java.exe", error: "Access is denied. (os error 5)" })).toBe("Couldn't start C:/jdk/bin/java.exe: Access is denied. (os error 5)");
    expect(launchCauseText({ kind: "client_jar_missing", message })).toBe("The client jar is missing, and no download address is given for it");
    expect(launchCauseText({ kind: "other", message })).toBe("See the full log for the cause");
  });
});

describe("批量动作里一项文件读写失败的原因", () => {
  it.each([
    ["拒绝访问。 (os error 5)", "Access to the file was denied."],
    ["另一个程序正在使用此文件，进程无法访问。 (os error 32)", "The file is in use by another program."],
    ["磁盘空间不足。 (os error 112)", "There isn't enough disk space."],
    ["系统找不到指定的文件。 (os error 2)", "The file no longer exists."],
    ["a.jar 不是 mods 目录里的 Mod 文件名", "The file couldn't be read or changed."],
    ["参数错误。 (os error 87)", "The file couldn't be read or changed."],
  ])("%s", (cause, expected) => {
    expect(fileFailureText(["读不出压缩包", cause])).toBe(expected);
  });
});
