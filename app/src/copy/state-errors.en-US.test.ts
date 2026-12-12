// 几个实例都没排上队时的汇总：后端错误的正文自带句号，列举时不能在分号前多出一个句号。
import { expect, it } from "vitest";
import { errorText } from "../state/errors";
import { IpcError } from "../ipc/errors";
import { STATE_ERROR_COPY } from "./state-errors";

it("逐个写明实例与原因，单复数分开，原因句尾的句号去掉", () => {
  const reason = errorText(new IpcError("instance_busy", "原文", { id: "A", activity: "moving" }));
  expect(STATE_ERROR_COPY.enqueueFailed([{ instance: "A", reason }])).toBe("1 instance couldn't be added to the download queue. “A”: “A” is being moved to another game directory. Try again later");
  expect(STATE_ERROR_COPY.enqueueFailed([{ instance: "A", reason: "x." }, { instance: "B", reason: "y" }])).toBe("2 instances couldn't be added to the download queue. “A”: x; “B”: y");
});
