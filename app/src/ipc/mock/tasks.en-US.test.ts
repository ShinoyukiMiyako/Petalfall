// 假后端预置的任务记录按界面语言写标题与详情，与真实下载写进日志的文案一致。
import { beforeEach, expect, it, vi } from "vitest";
import { loadTaskJournal } from "../tasks";
import { resetMocks } from ".";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

beforeEach(() => {
  resetMocks();
});

it("英文界面下预置的 Java 下载记录写英文标题与详情", async () => {
  const seed = await loadTaskJournal();
  expect(seed.tasks.map((t) => [t.kind, t.title, t.detail])).toEqual([["java", "Download Java 25", "Mojang 25.0.1 · Manual"]]);
});
