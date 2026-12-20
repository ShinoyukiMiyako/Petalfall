// 后端错误码的两张译表对着后端源码核对：后端能报出来的码一条不缺，后端没有的码一条不多。
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { UNKNOWN_ERROR_CODE } from "../ipc/errors";
import { backendErrorText, fileFailureText, launchCauseText } from "./backend-errors";
import * as enUS from "./backend-errors.en-US";
import * as zhTW from "./backend-errors.zh-TW";

const errorRs = readFileSync(new URL("../../src-tauri/src/commands/error.rs", import.meta.url), "utf8");
const launchRs = readFileSync(new URL("../../../crates/petalfall-core/src/launch.rs", import.meta.url), "utf8");

const captures = (source: string, pattern: RegExp) => [...source.matchAll(pattern)].map((match) => match[1]);

/** error.rs 的 code 模块：`pub const NAME: &str = "code";`。 */
const COMMAND_CODES = captures(errorRs, /pub const [A-Z0-9_]+: &str = "([a-z0-9_]+)";/g);
/** error.rs 的 auth_code：账户错误以变体名作码。 */
const AUTH_CODES = captures(errorRs, /AuthError::\w+(?:\(_\)| \{ \.\. \})? => "(\w+)",/g);
/** launch.rs 的 FailureCode::as_str：崩溃排查里启动失败时，失败码直接当错误码用。 */
const LAUNCH_CODES = captures(launchRs, /FailureCode::\w+ => "([a-z_]+)",/g);

describe("后端错误码的译表", () => {
  it("三处码表都读出来了", () => {
    expect(COMMAND_CODES).toContain("instance_move_blocked");
    expect(AUTH_CODES).toContain("XstsAdultVerificationRequired");
    expect(AUTH_CODES).toContain("TextureUploadNotAllowed");
    expect(AUTH_CODES).toContain("ReloginRequired");
    expect(LAUNCH_CODES).toContain("natives_in_use");
  });

  it.each([
    ["英文", enUS],
    ["繁体", zhTW],
  ])("%s表的码与后端的码一一对应，另有一条给没有错误码的错误", (_, table) => {
    const backend = new Set([...COMMAND_CODES, ...AUTH_CODES, ...LAUNCH_CODES, UNKNOWN_ERROR_CODE]);
    expect(Object.keys(table.BACKEND_ERROR_TEXT).sort()).toEqual([...backend].sort());
  });
});

describe("简体中文界面", () => {
  it("照写后端原文，不看错误码与 detail", () => {
    expect(backendErrorText({ code: "io", message: "文件 IO 失败: D:/a.jar", detail: { path: "D:/a.jar" } })).toBe("文件 IO 失败: D:/a.jar");
    expect(backendErrorText({ code: "早先的码", message: "原文" })).toBe("原文");
  });

  it("启动失败的原因照写原文", () => {
    expect(launchCauseText({ kind: "status", message: "HTTP 状态码 404: https://a/a.jar", url: "https://a/a.jar", status: 404 })).toBe("HTTP 状态码 404: https://a/a.jar");
  });

  it("文件读写失败写整条原因链", () => {
    expect(fileFailureText(["读不出压缩包", "拒绝访问。 (os error 5)"])).toBe("读不出压缩包：拒绝访问。 (os error 5)");
  });
});
