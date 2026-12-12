import { describe, expect, it } from "vitest";
import { IpcError } from "../ipc/errors";
import { describeError, gameDirDataRejectionOf } from "./errors";
import { wordedMoveBlocker, wordedRollbackCheck } from "./worded-reasons";

const PATH = "D:\\HMCL\\.minecraft";

describe("带种类的原因写成字符串", () => {
  it("游戏目录的格式记录读不懂：拒绝的 detail 里是写好的句子", () => {
    const error = new IpcError("data_format_unreadable", "原文", { path: PATH, reason: { kind: "not_object", found: "array" } });
    expect(gameDirDataRejectionOf(error)).toEqual({ kind: "unreadable", detail: { path: PATH, reason: "不是 JSON 对象，而是数组" } });
    expect(describeError(error)).toBe(`游戏目录 ${PATH} 中的格式记录无法解析（不是 JSON 对象，而是数组）。为避免损坏目录中的实例，本次未打开该目录。`);
  });

  it("移动的拦截项：后端给的换成句子，任务日志里写好的与别的种类原样", () => {
    expect(wordedMoveBlocker({ kind: "data_format_unreadable", path: PATH, reason: { kind: "no_number" } })).toEqual({ kind: "data_format_unreadable", path: PATH, reason: "缺 data_format" });
    const logged = { kind: "data_format_unreadable", path: PATH, reason: "缺 data_format" } as const;
    expect(wordedMoveBlocker(logged)).toEqual(logged);
    expect(wordedMoveBlocker({ kind: "name_taken" })).toEqual({ kind: "name_taken" });
  });

  it("变更历史能否回滚：不可回滚的原因换成句子，可回滚的仍是 null", () => {
    expect(wordedRollbackCheck({ event_id: "2-001", can_rollback: false, reason: { kind: "backup_missing", backup: "sodium.jar.old" } })).toEqual({
      event_id: "2-001",
      can_rollback: false,
      reason: "备份文件 sodium.jar.old 已不在 mods 目录里",
    });
    expect(wordedRollbackCheck({ event_id: "2-002", can_rollback: true, reason: null })).toEqual({ event_id: "2-002", can_rollback: true, reason: null });
  });
});
