// 英文界面上错误的正文：按错误码取译文，后端的中文原文与原因链只留给「复制错误信息」。
import { describe, expect, it } from "vitest";
import { fileUnavailableText } from "../copy/pack-source";
import { IpcError } from "../ipc/errors";
import { APP_NAME_EN } from "../lib/app-info";
import { asSkinServiceError, describeError, describeErrorRecord, errorDetail, errorRecordText, errorRecordWithCauses, errorText, itemFailureReason } from "./errors";

describe("通知正文与原位正文", () => {
  it("同一句译文，状态码写在句子里，不再用全角括号附在末尾；内嵌的错误记录同理", () => {
    const record = { code: "download_failed", message: "下载失败", detail: { status: 503 } };
    const error = new IpcError(record.code, record.message, record.detail);
    for (const text of [describeError(error), errorText(error), describeErrorRecord(record), errorRecordText(record)]) {
      expect(text).toBe("The download failed. The server returned HTTP 503.");
    }
  });

  it("同一个服务故障码，皮肤与披风的请求说皮肤服务，其余说登录服务", () => {
    const error = new IpcError("ServiceUnavailable", "登录服务暂时不可用（获取游戏档案：HTTP 503）", { step: "获取游戏档案", status: 503 });
    expect(describeError(asSkinServiceError(error))).toBe("The skin service is temporarily unavailable. Try again later");
    expect(describeError(error)).toBe("The sign-in service is temporarily unavailable (HTTP 503).");
  });

  it("XErr 写在句子里", () => {
    expect(describeError(new IpcError("XstsBanned", "该 Xbox 账户已被封禁，无法登录（XErr 2148916227）", { xerr: 2148916227 }))).toBe(
      "This Xbox account has been banned, so it can't be used to sign in (XErr 2148916227).",
    );
  });

  it("目录的数据格式拒绝写出目录，引用文件不可用按状态写", () => {
    expect(describeError(new IpcError("data_format_unreadable", "原文", { path: "D:\\Games", reason: { kind: "no_number" } }))).toContain("The data format record in the game directory D:\\Games can't be read (data_format is missing).");
    expect(describeError(new IpcError("pack_file_unavailable", "原文", { state: "malware" }))).toBe(fileUnavailableText("malware"));
  });

  it("补全被拒按原因的种类写整句，不带后端的中文原文；同一个码的其余失败照码表取句", () => {
    const refused = (reason: unknown) => describeError(new IpcError("instance_failed", "后端原文", { id: "Survival", reason }));
    expect(refused({ kind: "unrepairable", unrepairable: { kind: "modpack" }, broken_reason: null })).toBe(
      "“Survival” can't be repaired: The modpack import didn't finish, and a repair can't restore the missing mods and config files. Delete this instance and import the modpack again.",
    );
    expect(refused({ kind: "external_loader", loader: "OptiFine" })).toBe("“Survival” can't be repaired: OptiFine is installed. Only Fabric, Quilt, Forge, NeoForge, and OptiFine releases installed on their own can be reinstalled, so OptiFine would be lost.");
    expect(refused({ kind: "no_loader" })).toBe("“Survival” can't be repaired: No loader is installed, so there's nothing to reinstall.");
    expect(refused("缺少版本 JSON")).toBe("The version files of “Survival” are missing or damaged, so it can't be used.");
  });

  it("没有错误码的错误给笼统的一句；前端自身的错误照写错误信息，非 Error 的抛出值照写", () => {
    expect(errorText(new IpcError("unknown", "后端返回无法识别的错误：3"))).toBe(`Something went wrong in ${APP_NAME_EN}. If this keeps happening, please report it and include the error details.`);
    expect(errorText(new TypeError("x is not a function"))).toBe("x is not a function");
    expect(errorText("boom")).toBe("boom");
  });

  it("「复制错误信息」仍是后端原文", () => {
    expect(errorDetail(new IpcError("io", "文件 IO 失败: D:/a.jar", { causes: ["拒绝访问。 (os error 5)"] }))).toBe("IpcError(io): 文件 IO 失败: D:/a.jar\n原因：拒绝访问。 (os error 5)");
  });
});

it("带原因链的写法在这里只给译文：原因链里有中文，不接在后面", () => {
  expect(errorRecordWithCauses({ code: "download_failed", message: "下载失败", detail: { status: 503, causes: ["连接被重置"] } })).toBe("The download failed. The server returned HTTP 503.");
});

it("任务日志里的记录没有 detail：命令报错时必带 detail 的码也给笼统的一句，不抛错", () => {
  expect(errorRecordText({ code: "instance_busy", message: "实例 1.21 正在运行，请稍后重试" })).toBe("The instance is in use. Try again later.");
  expect(errorRecordText({ code: "game_dir_data_too_new", message: "原文" })).toBe(`The current game directory has been used by a newer version of ${APP_NAME_EN}, and this version can't read the instances in it.`);
});

describe("批量动作里一项失败的原因", () => {
  it("文件读写失败：按原因链里的系统错误码写，不带逐项不同的路径，同一种原因能归成一句", () => {
    const failure = (path: string) => itemFailureReason({ code: "mod_platform_failed", message: `文件 IO 失败: ${path}`, detail: { path, causes: ["拒绝访问。 (os error 5)"] } });
    expect(failure("D:/mods/a.jar")).toBe("Access to the file was denied.");
    expect(failure("D:/mods/b.jar")).toBe(failure("D:/mods/a.jar"));
  });

  it("没有原因链、或正文本身说得清的错误：按错误码取译文", () => {
    expect(itemFailureReason({ code: "io", message: "文件 IO 失败: D:/mods/a.jar", detail: { path: "D:/mods/a.jar", causes: [] } })).toBe("Couldn't read or write D:/mods/a.jar.");
    expect(itemFailureReason({ code: "mod_file_busy", message: "sodium.jar 正被其他程序占用", detail: { path: "D:/mods/sodium.jar" } })).toBe(
      "D:/mods/sodium.jar is in use by another program, possibly a running game. Stop the game and try again.",
    );
  });
});
