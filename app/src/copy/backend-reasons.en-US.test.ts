import { describe, expect, it } from "vitest";
import { APP_NAME_EN } from "../lib/app-info";
import { failureReasonText, foreignBrokenReasonText, foreignInvalidErrorText, foreignUnsupportedErrorText, ignoredReasonText, moveFollowUpReasonText, publishStageText, rollbackBlockText, stampProblemText, unsupportedComponentText, versionsTruncatedText } from "./backend-reasons";

const IO = { kind: "io", path: "D:\\mc", error: "Access is denied. (os error 5)" } as const;

describe("后端原因的英文说法", () => {
  it("不迁移的设置与不导入的组件", () => {
    expect(ignoredReasonText({ kind: "no_counterpart" })).toBe(`${APP_NAME_EN} has no matching setting`);
    expect(ignoredReasonText({ kind: "enter_manually" })).toBe("Not imported automatically. You can enter it in the instance settings");
    expect(ignoredReasonText({ kind: "java_not_absolute", path: "jre\\bin\\java.exe" })).toBe("The Java path isn't an absolute path: jre\\bin\\java.exe");
    expect(unsupportedComponentText({ kind: "customized", name: "Minecraft" })).toBe("custom changes to Minecraft");
  });

  it("嵌着的位置、类型、路径问题与失败原因都是英文", () => {
    expect(foreignInvalidErrorText("D:\\a.json", { kind: "json", fault: "value", line: 2, column: 7 })).toBe("Couldn't parse D:\\a.json: The file contains an invalid value at line 2, column 7.");
    expect(foreignInvalidErrorText("D:\\a.json", { kind: "wrong_type", key: "width", expected: "string_or_number" })).toBe("Couldn't parse D:\\a.json: width should be a string or a number.");
    expect(foreignInvalidErrorText("D:\\a.json", { kind: "unsafe_game_version", version: "a/b", problem: "separator" })).toBe(
      "Couldn't parse D:\\a.json: The game version “a/b” isn't valid (contains a path separator).",
    );
    expect(foreignUnsupportedErrorText("D:\\a", { kind: "several_loaders", names: ["Fabric Loader", "Forge"] })).toBe("Couldn't import D:\\a: The instance uses more than one loader: Fabric Loader, Forge.");
    expect(failureReasonText({ kind: "foreign_invalid", path: "D:\\a.json", reason: { kind: "pack_format" } })).toBe("Couldn't parse D:\\a.json: Only format version 1 is supported");
    expect(foreignBrokenReasonText({ kind: "foreign_unsupported", dir: "D:\\a", reason: { kind: "prism_loader", name: "Legacy Fabric" } })).toBe("The loader Legacy Fabric isn't supported");
    expect(foreignBrokenReasonText({ kind: "foreign_invalid", path: "D:\\a.json", reason: { kind: "pack_format" } })).toBe("Couldn't parse D:\\a.json: Only format version 1 is supported");
  });

  it("游玩记录与崩溃报告读不懂、格式版本不认识", () => {
    expect(failureReasonText({ kind: "play_records", path: "D:\\p.json", error: "EOF" })).toBe("Couldn't parse the play history in D:\\p.json: EOF");
    expect(failureReasonText({ kind: "other", text: "实例目录不存在" })).toBe(`Reading or processing failed. See the ${APP_NAME_EN} log for details`);
    expect(failureReasonText({ kind: "record_format", path: "D:\\c.json", record: "crash_report", found: 9, supported: [1, 2] })).toBe(
      `The crash report in D:\\c.json uses format version 9, but this version of ${APP_NAME_EN} only supports 1 and 2`,
    );
  });

  it("移动没跟过去的原因：有没有失败原因各是一句通顺的话", () => {
    expect(moveFollowUpReasonText({ kind: "backups_not_merged", original: "C:\\b", cause: null })).toBe("Some of the original backups weren't merged into the target and are still in C:\\b");
    expect(moveFollowUpReasonText({ kind: "backups_not_merged", original: "C:\\b", cause: IO })).toBe(
      "Some of the original backups weren't merged into the target and are still in C:\\b: Couldn't read or write D:\\mc: Access is denied. (os error 5)",
    );
  });

  it("变更历史不可回滚的原因与升级预检的截断", () => {
    expect(rollbackBlockText({ kind: "superseded", file_name: "lib-1.1.jar" })).toBe("lib-1.1.jar has been updated again since then. Roll back the later update first");
    expect(rollbackBlockText({ kind: "backup_missing", backup: "lib-1.0.jar.old" })).toBe("The backup file lib-1.0.jar.old is no longer in the mods folder");
    expect(versionsTruncatedText()).toBe("This mod has too many versions on the platform, so not all of them could be loaded");
  });

  it("格式记录读不懂的原因；发布进度的数目分单复数", () => {
    expect(stampProblemText({ kind: "not_object", found: "array" })).toBe("found an array instead of a JSON object");
    expect(stampProblemText({ kind: "not_integer", found: "null" })).toBe("data_format is null, not an integer");
    expect(publishStageText({ kind: "hash", count: 1 })).toBe("Reading and hashing 1 file");
    expect(publishStageText({ kind: "query_modrinth", count: 5 })).toBe("Looking up 5 mods on Modrinth");
    expect(publishStageText({ kind: "write", count: 0 })).toBe("Writing the manifest and 0 new self-hosted files");
    expect(publishStageText({ kind: "write", count: 1 })).toBe("Writing the manifest and 1 new self-hosted file");
  });
});
