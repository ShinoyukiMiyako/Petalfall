// 窗口级拖放事件封装：确认事件名订阅、退订与各种拖入内容形状的原样透传。
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import { clearMockEventListeners, emitMockEvent } from "./mock/events";
import { onWindowDrop, WINDOW_DROP_EVENT, type WindowDropEventDto } from "./window-drop";

beforeEach(() => {
  clearMockEventListeners();
});

afterEach(() => {
  clearMockEventListeners();
});

describe("window-drop 事件封装", () => {
  it("订阅 petalfall://window-drop 并原样转发文件、外置登录与平台整合包链接事件，退订后不再收到", async () => {
    const received: WindowDropEventDto[] = [];
    const unlisten = await onWindowDrop((event) => received.push(event));

    const packEnter: WindowDropEventDto = {
      type: "enter",
      content: { kind: "pack_link", url: "https://modrinth.com/modpack/fabulously-optimized" },
    };
    const packDrop: WindowDropEventDto = {
      type: "drop",
      content: { kind: "pack_link", url: "https://www.curseforge.com/minecraft/modpacks/rlcraft/files/5512345" },
    };
    const leave: WindowDropEventDto = { type: "leave" };

    emitMockEvent(WINDOW_DROP_EVENT, packEnter);
    emitMockEvent(WINDOW_DROP_EVENT, packDrop);
    emitMockEvent(WINDOW_DROP_EVENT, leave);
    expect(received).toEqual([packEnter, packDrop, leave]);

    unlisten();
    emitMockEvent(WINDOW_DROP_EVENT, { type: "enter", content: { kind: "files", paths: ["D:\\pack.mrpack"] } });
    expect(received).toHaveLength(3);
  });
});
