// 繁体界面上错误的正文：按错误码取译文，不带简体界面的全角括号后缀，也不露出简体的原因链。
import { expect, it } from "vitest";
import { IpcError } from "../ipc/errors";
import { describeError, errorRecordText, itemFailureReason } from "./errors";

it("正文按错误码取繁体译文", () => {
  expect(describeError(new IpcError("ServiceUnavailable", "登录服务暂时不可用（刷新令牌：HTTP 503）", { step: "刷新令牌", status: 503 }))).toBe("登入服務暫時無法使用（HTTP 503）");
  expect(errorRecordText({ code: "instance_busy", message: "实例 1.21 正在运行，请稍后重试" })).toBe("此實例正在使用中，請稍後重試");
  expect(itemFailureReason({ code: "io", message: "文件 IO 失败: D:/mods/a.jar", detail: { causes: ["另一个程序正在使用此文件，进程无法访问。 (os error 32)"] } })).toBe("檔案正由其他程式使用");
});
