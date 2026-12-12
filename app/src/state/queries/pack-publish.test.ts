import { afterEach, describe, expect, it, vi } from "vitest";
import { clearMockEventListeners, emitMockEvent } from "../../ipc/mock/events";
import { CORE_EVENT } from "../../ipc/tasks";
import { onCoreEvent, type CoreEvent } from "./pack-publish";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

afterEach(clearMockEventListeners);

describe("发布弹窗订阅的进度事件", () => {
  it("发布的阶段写成一句、以 stage 的样子给出，其余事件原样", async () => {
    const seen: CoreEvent[] = [];
    await onCoreEvent((event) => seen.push(event));
    emitMockEvent(CORE_EVENT, { kind: "publish", task_id: "p1", stage: { kind: "write", count: 3 } });
    const phase = { kind: "phase", task_id: "p1", plan: ["export_hash"], index: 0 };
    emitMockEvent(CORE_EVENT, phase);
    expect(seen).toEqual([{ kind: "stage", task_id: "p1", message: "写出清单与 3 个新增自托管文件" }, phase]);
  });
});
