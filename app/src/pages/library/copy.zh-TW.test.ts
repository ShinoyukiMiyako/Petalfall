import { expect, it } from "vitest";
import { unreadableHint } from "../../copy/instance-state";
import { LIBRARY_COPY, REPAIR_BODY_COPY } from "./copy";

it("修复横幅（繁体）：标题写总数与可修复的个数，摘要按类计数，明细的原因后接怎么恢复", () => {
  const { kind, summary, unreadable } = REPAIR_BODY_COPY;
  expect(LIBRARY_COPY.partlyRepairableTitle(4, 1)).toBe("4 個實例無法啟動，其中 1 個可修復");
  expect(
    summary([
      { count: 1, kind: kind.repairable },
      { count: 2, kind: kind.lost },
      { count: 1, kind: kind.unreadable },
    ]),
  ).toBe("1 個缺少遊戲檔案，2 個版本 JSON 遺失或損毀，1 個版本 JSON 無法讀取");
  expect(unreadable("拒絕存取", unreadableHint(false))).toBe(`暫時無法啟動：拒絕存取。${unreadableHint(false)}`);
});
