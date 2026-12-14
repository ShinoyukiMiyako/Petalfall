// 假后端预置的任务记录按模拟配置的界面语言写标题与详情，与真实下载写进日志的文案一致。
import { beforeEach, expect, it, vi } from "vitest";
import { updateConfig } from "../config";
import { loadTaskJournal } from "../tasks";
import { resetMocks } from ".";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

beforeEach(() => {
  resetMocks();
});

it.each([
  ["zh-CN", "下载 Java 25", "Mojang 25.0.1 · 手动"],
  ["en-US", "Download Java 25", "Mojang 25.0.1 · Manual"],
  ["zh-TW", "下載 Java 25", "Mojang 25.0.1 · 手動"],
] as const)("界面语言为 %s 时，预置的 Java 下载记录写这种语言的标题与详情", async (language, title, detail) => {
  await updateConfig({ language });
  const seed = await loadTaskJournal();
  expect(seed.tasks.map((t) => [t.kind, t.title, t.detail])).toEqual([["java", title, detail]]);
});
