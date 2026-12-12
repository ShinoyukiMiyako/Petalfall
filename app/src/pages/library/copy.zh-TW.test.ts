import { expect, it } from "vitest";
import { unreadableHint } from "../../copy/instance-state";
import { LIBRARY_COPY } from "./copy";

it("修复横幅的正文（繁体）：修得好的、原因相同的修不好的各并成一句，名单用顿号隔开；读不出来的末尾说怎么恢复", () => {
  const lost = "缺少版本 JSON。";
  expect(
    LIBRARY_COPY.repairBody(
      ["甲", "乙"],
      [
        { name: "舊檔一", reason: lost, exit: "delete" },
        { name: "同步的", reason: "拒絕存取。", exit: "rescan", pending: false },
        { name: "舊檔二", reason: lost, exit: "delete" },
      ],
    ),
  ).toBe(`「甲」、「乙」缺少遊戲檔案，補齊後即可啟動。「舊檔一」、「舊檔二」無法透過補齊檔案修復：缺少版本 JSON。「同步的」暫時無法啟動：拒絕存取。${unreadableHint(false)}`);
});
