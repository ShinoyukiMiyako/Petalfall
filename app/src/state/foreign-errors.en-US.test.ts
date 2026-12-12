import { describe, expect, it } from "vitest";
import { IpcError } from "../ipc/errors";
import { errorRecord, errorText } from "./errors";

describe("其他启动器的实例报错", () => {
  it("按 detail 里的种类写英文整句，任务失败记录记下的也是这一句", () => {
    const unsupported = new IpcError("foreign_instance_unsupported", "后端原文", { dir: "D:\\Prism\\a", reason: { kind: "no_game_version" } });
    expect(errorText(unsupported)).toBe("Couldn't import D:\\Prism\\a: The game version is missing.");
    expect(errorRecord(unsupported)).toEqual({ code: "foreign_instance_unsupported", message: "Couldn't import D:\\Prism\\a: The game version is missing." });
    const invalid = new IpcError("foreign_instance_invalid", "后端原文", { path: "D:\\a.json", reason: { kind: "no_minecraft" } });
    expect(errorText(invalid)).toBe("Couldn't parse D:\\a.json: The Minecraft component is missing.");
  });

  it("没有 detail 时按错误码给笼统的一句，不露出后端原文", () => {
    expect(errorText(new IpcError("foreign_instance_unsupported", "后端原文"))).toMatch(/^This instance can't be imported\./);
  });
});
