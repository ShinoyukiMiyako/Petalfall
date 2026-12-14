import { describe, expect, it } from "vitest";
import type { IgnoredReasonDto } from "../ipc/backend-reasons";
import { APP_NAME } from "../lib/app-info";
import { failureReasonText, foreignBrokenReasonText, foreignInvalidErrorText, foreignUnsupportedErrorText, ignoredReasonText, moveFollowUpReasonText, publishStageText, rollbackBlockText, stampProblemText, unsupportedComponentText, versionsTruncatedText } from "./backend-reasons";

// 这些句子与后端 Display 给出的逐字相同（crates/petalfall-core 的 foreign/reason.rs、failure.rs、instance_move.rs、event.rs
// 与 crates/petalfall-release 的 data_format.rs），那边的用例拿同样的参数核对同样的句子。
const IO = { kind: "io", path: "D:\\mc", error: "拒绝访问。 (os error 5)" } as const;
const IO_TEXT = "文件 IO 失败: D:\\mc：拒绝访问。 (os error 5)";

describe("后端原因的简体说法", () => {
  it("不迁移的设置与不导入的组件", () => {
    expect(ignoredReasonText({ kind: "pcl_java_elsewhere" })).toBe(`PCL 将此项保存在其他文件中，${APP_NAME}无法读取`);
    expect(ignoredReasonText({ kind: "java_not_in_folder", path: "C:\\Java" })).toBe("C:\\Java 中未找到 Java");
    expect(ignoredReasonText({ kind: "window_out_of_range", width: 0, height: 480 })).toBe(`窗口大小 0 × 480 超出${APP_NAME}允许的范围`);
    expect(unsupportedComponentText({ kind: "component", name: "OptiFine HD U G5" })).toBe("OptiFine HD U G5");
    expect(unsupportedComponentText({ kind: "customized", name: "Minecraft" })).toBe("Minecraft 的自定义修改");
  });

  it("读不出、导入不了的实例：嵌着的位置、类型与路径问题填进同一句", () => {
    const path = "D:\\Prism\\mmc-pack.json";
    expect(foreignInvalidErrorText(path, { kind: "json", fault: "syntax", line: 3, column: 3 })).toBe(`无法解析 ${path}：JSON 格式无效（第 3 行第 3 列）`);
    expect(foreignInvalidErrorText(path, { kind: "launch_settings", fault: "value", line: 2, column: 7 })).toBe(`无法解析 ${path}：实例的启动设置无效（第 2 行第 7 列的取值无效）`);
    expect(foreignInvalidErrorText(path, { kind: "wrong_type", key: "permSize", expected: "string_array" })).toBe(`无法解析 ${path}：permSize 应为字符串数组`);
    expect(foreignInvalidErrorText(path, { kind: "unsafe_component_version", uid: "net.minecraft", version: "..", problem: "dot_segment" })).toBe(
      `无法解析 ${path}：net.minecraft 的版本号「..」无效：含 . 或 .. 段`,
    );
    expect(foreignUnsupportedErrorText("D:\\Prism\\a", { kind: "several_loaders", names: ["Fabric Loader", "Forge"] })).toBe("无法导入 D:\\Prism\\a：实例同时使用了多个加载器：Fabric Loader、Forge");
    expect(failureReasonText({ kind: "foreign_unsupported", dir: "D:\\Prism\\a", reason: { kind: "not_installed" } })).toBe("无法导入 D:\\Prism\\a：Modrinth App 中尚未安装完成");
    expect(foreignUnsupportedErrorText("D:\\mc", { kind: "current_game_directory" })).toBe(`无法导入 D:\\mc：此文件夹已是${APP_NAME}的当前游戏目录，其中的版本已显示在实例库中`);
    expect(foreignUnsupportedErrorText("D:\\mc", { kind: "added_game_directory" })).toBe(
      `无法导入 D:\\mc：此文件夹已是${APP_NAME}的游戏目录。请在「游戏目录」中切换到此文件夹，其中的版本将直接作为实例显示`,
    );
    expect(failureReasonText({ kind: "instance_settings", path: "D:\\a.json", error: "EOF" })).toBe("解析 版本设置 失败: D:\\a.json：EOF");
    expect(failureReasonText({ kind: "other", text: "后端原文" })).toBe("后端原文");
  });

  it("导入列表里读不出的一行：导入不了的只写原因，不带「无法导入」与路径；其余同一次失败的原因", () => {
    expect(foreignBrokenReasonText({ kind: "foreign_unsupported", dir: "D:\\Prism\\a", reason: { kind: "prism_loader", name: "Legacy Fabric" } })).toBe("不支持加载器 Legacy Fabric");
    expect(foreignBrokenReasonText({ kind: "foreign_unsupported", dir: "D:\\Prism\\a", reason: { kind: "not_installed" } })).toBe("Modrinth App 中尚未安装完成");
    expect(foreignBrokenReasonText({ kind: "foreign_invalid", path: "D:\\Prism\\a\\mmc-pack.json", reason: { kind: "pack_format" } })).toBe("无法解析 D:\\Prism\\a\\mmc-pack.json：只支持格式版本 1");
    expect(foreignBrokenReasonText(IO)).toBe(IO_TEXT);
  });

  it("游玩记录与崩溃报告读不懂、格式版本不认识", () => {
    expect(failureReasonText({ kind: "play_records", path: "D:\\p.json", error: "EOF" })).toBe("解析 游玩记录 失败: D:\\p.json：EOF");
    expect(failureReasonText({ kind: "crash_report", path: "D:\\c.json", error: "EOF" })).toBe("解析 崩溃报告 失败: D:\\c.json：EOF");
    expect(failureReasonText({ kind: "record_format", path: "D:\\p.json", record: "play_records", found: 9, supported: [1, 2] })).toBe("解析 游玩记录 失败: D:\\p.json：格式版本是 9，当前只能识别 1 与 2");
    expect(failureReasonText({ kind: "record_format", path: "D:\\c.json", record: "crash_report", found: 9, supported: [1, 2] })).toBe("解析 崩溃报告 失败: D:\\c.json：格式版本为 9，当前只支持 [1, 2]");
  });

  it("移动没跟过去的原因：有失败原因的接在后面，没有的不留冒号", () => {
    expect(moveFollowUpReasonText({ kind: "failed", cause: IO })).toBe(IO_TEXT);
    expect(moveFollowUpReasonText({ kind: "backups_not_merged", original: "C:\\b", cause: null })).toBe("原备份未全部合并到目标，仍保留在 C:\\b");
    expect(moveFollowUpReasonText({ kind: "staged_backups_not_merged", staged: "D:\\s", original: "C:\\b", cause: IO })).toBe(
      `暂存中仍有未合并到目标的备份（D:\\s），原备份保留在 C:\\b：${IO_TEXT}`,
    );
    expect(moveFollowUpReasonText({ kind: "backups_unreachable", cause: IO, original: "C:\\b" })).toBe(`无法访问目标中的备份（${IO_TEXT}），原备份保留在 C:\\b`);
    expect(moveFollowUpReasonText({ kind: "staged_undecided", cause: IO })).toBe(`无法访问目标中的实例（${IO_TEXT}），未删除暂存中的副本`);
    expect(moveFollowUpReasonText({ kind: "not_from_move" })).toBe("不是本次移动放入的内容，未删除");
  });

  it("格式记录读不懂的原因与发布进度", () => {
    expect(stampProblemText({ kind: "not_object", found: "array" })).toBe("不是 JSON 对象，而是数组");
    expect(stampProblemText({ kind: "not_integer", found: "bool" })).toBe("data_format 是布尔值，不是整数");
    expect(stampProblemText({ kind: "out_of_range", found: "0" })).toBe("data_format 不是 1 到 4294967295 之间的整数：0");
    expect(stampProblemText({ kind: "no_number" })).toBe("缺 data_format");
    expect(publishStageText({ kind: "hash", count: 12 })).toBe("读取并计算 12 个文件的哈希");
    expect(publishStageText({ kind: "query_curseforge", count: 6 })).toBe("向 CurseForge 查询 6 个文件");
    expect(publishStageText({ kind: "verify" })).toBe("签名并自校验清单");
    expect(publishStageText({ kind: "published", path: "D:\\发布" })).toBe("已发布到 D:\\发布");
  });

  it("变更历史不可回滚的原因与升级预检的截断", () => {
    expect(rollbackBlockText({ kind: "reverted" })).toBe("该更新已回滚");
    expect(rollbackBlockText({ kind: "superseded", file_name: "lib-1.1.jar" })).toBe("lib-1.1.jar 之后又更新过，请先回滚之后的那次更新");
    expect(rollbackBlockText({ kind: "backup_missing", backup: "lib-1.0.jar.old" })).toBe("备份文件 lib-1.0.jar.old 已不在 mods 目录里");
    expect(rollbackBlockText({ kind: "install" })).toBe("安装事件不支持回滚，请直接移除对应文件");
    expect(rollbackBlockText({ kind: "remove" })).toBe("移除事件不支持回滚");
    expect(rollbackBlockText({ kind: "rollback" })).toBe("回滚事件本身不可再回滚");
    expect(versionsTruncatedText()).toBe("平台上的版本过多，未能全部读取");
  });

  it("不认识的种类是前后端契约破坏，当场报错", () => {
    expect(() => ignoredReasonText({ kind: "brand_new" } as unknown as IgnoredReasonDto)).toThrow("后端给的原因种类不认识");
  });
});
