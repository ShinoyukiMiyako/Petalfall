// 原位显示错误的正文在非简体界面上走 describeError 的规则。
import { expect, it } from "vitest";
import { IpcError } from "../ipc/errors";
import { describeError, errorRecordText, errorText } from "./errors";

it("非简体界面按 describeError 的规则给正文，内嵌的错误记录同理", () => {
  const error = new IpcError("download_failed", "下载失败", { status: 503 });
  expect(describeError(error)).toBe("下载失败（503）");
  expect(errorText(error)).toBe("下载失败（503）");
  expect(errorRecordText({ code: "download_failed", message: "下载失败", detail: { status: 503 } })).toBe("下载失败（503）");
  expect(errorText("坏了")).toBe("坏了");
});
