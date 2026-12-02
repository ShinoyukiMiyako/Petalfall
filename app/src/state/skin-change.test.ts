// @vitest-environment jsdom
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../ipc/errors";
import type { SkinChangeDto } from "../ipc/skins";
import { render } from "../test/dom";
import { resources } from "./resource";
import { changeSkin, rateLimitedUntil, SKIN_COOLDOWN_DEFAULT_MS, useSkinChanging } from "./skin-change";

interface Pending {
  resolve(change: SkinChangeDto): void;
  reject(error: unknown): void;
}

const ipc = vi.hoisted(() => ({ calls: [] as unknown[][], pending: [] as Pending[] }));

vi.mock("../ipc/skins", async (orig) => {
  const call = (...args: unknown[]) => {
    ipc.calls.push(args);
    return new Promise<SkinChangeDto>((resolve, reject) => ipc.pending.push({ resolve, reject }));
  };
  return {
    ...(await orig<typeof import("../ipc/skins")>()),
    uploadSkin: (uuid: string, key: string, model: string) => call("upload", uuid, key, model),
    resetSkin: (uuid: string) => call("reset", uuid),
  };
});

const HANAMI = "6a1f0c0e4b5d4c3e9f2a7b8c9d0e1f20";
const YOZAKURA = "b7c2d3e4f5a64b7c8d9e0f1a2b3c4d5e";
const DRAFT = "0123456789abcdef0123456789abcdef01234567";
const CHANGED: SkinChangeDto = {
  skin: { kind: "remote", sha1: "89abcdef0123456789abcdef0123456789abcdef", model: "slim", hat: true },
  previous: { kind: "default" },
  notes: [],
};

/** 订阅两个账户的皮肤查询，返回各自的取数次数。 */
async function watchSkins() {
  const hanami = vi.fn(() => Promise.resolve(null));
  const yozakura = vi.fn(() => Promise.resolve(null));
  const off = [resources.subscribe(`skin:${HANAMI}`, hanami, () => undefined), resources.subscribe(`skin:${YOZAKURA}`, yozakura, () => undefined)];
  await act(async () => undefined);
  return { hanami, yozakura, off: () => off.forEach((f) => f()) };
}

/** 挂一个读 useSkinChanging 的组件，返回它每次渲染看到的集合。 */
function watchChanging(): ReadonlySet<string>[] {
  const seen: ReadonlySet<string>[] = [];
  function Probe() {
    seen.push(useSkinChanging());
    return null;
  }
  render(createElement(Probe));
  return seen;
}

beforeEach(() => {
  ipc.calls.length = 0;
  ipc.pending.length = 0;
});

afterEach(() => {
  resources.clear();
});

describe("换皮肤", () => {
  it("进行中账户在集合里；换好后这个账户的 skin 查询重取、别的账户不动，结束后移出集合", async () => {
    const skins = await watchSkins();
    const seen = watchChanging();
    expect(seen.at(-1)).toEqual(new Set());

    let done!: Promise<unknown>;
    await act(async () => {
      done = changeSkin(HANAMI, { kind: "upload", draftKey: DRAFT, model: "slim" });
    });
    expect(ipc.calls).toEqual([["upload", HANAMI, DRAFT, "slim"]]);
    expect(seen.at(-1)).toEqual(new Set([HANAMI]));
    expect(skins.hanami).toHaveBeenCalledTimes(1);

    await act(async () => {
      ipc.pending[0].resolve(CHANGED);
      await expect(done).resolves.toEqual({ kind: "changed", change: CHANGED });
    });
    expect(skins.hanami).toHaveBeenCalledTimes(2);
    expect(skins.yozakura).toHaveBeenCalledTimes(1);
    expect(seen.at(-1)).toEqual(new Set());
    skins.off();
  });

  it("失败原样抛出、不让皮肤查询失效，账户同样移出集合", async () => {
    const skins = await watchSkins();
    const seen = watchChanging();
    const rejected = new IpcError("TextureRejected", "皮肤服务拒绝了这次更换（HTTP 400）：Content is not an image", {
      status: 400,
      error: null,
      error_message: "Content is not an image",
    });

    let done!: Promise<unknown>;
    await act(async () => {
      done = changeSkin(HANAMI, { kind: "reset" });
    });
    expect(ipc.calls).toEqual([["reset", HANAMI]]);
    expect(seen.at(-1)).toEqual(new Set([HANAMI]));

    await act(async () => {
      ipc.pending[0].reject(rejected);
      await expect(done).rejects.toBe(rejected);
    });
    expect(skins.hanami).toHaveBeenCalledTimes(1);
    expect(seen.at(-1)).toEqual(new Set());
    skins.off();
  });

  it("同一账户叠着换两次时，先结束的那次不把它移出集合", async () => {
    const seen = watchChanging();
    let first!: Promise<unknown>;
    let second!: Promise<unknown>;
    await act(async () => {
      first = changeSkin(HANAMI, { kind: "upload", draftKey: DRAFT, model: "wide" });
      second = changeSkin(HANAMI, { kind: "reset" });
    });
    await act(async () => {
      ipc.pending[0].resolve(CHANGED);
      await first;
    });
    expect(seen.at(-1)).toEqual(new Set([HANAMI]));
    await act(async () => {
      ipc.pending[1].resolve(CHANGED);
      await second;
    });
    expect(seen.at(-1)).toEqual(new Set());
  });

  it("要重新登录、应用未获批准、缺 client_id 分流成三种结局，不让皮肤查询失效", async () => {
    const skins = await watchSkins();
    for (const [code, kind] of [
      ["ReloginRequired", "expired"],
      ["AppNotApproved", "not_approved"],
      ["MsaClientIdMissing", "no_client_id"],
    ] as const) {
      const done = changeSkin(HANAMI, { kind: "reset" });
      ipc.pending.at(-1)?.reject(new IpcError(code, code));
      await expect(done).resolves.toEqual({ kind });
    }
    await act(async () => undefined);
    expect(skins.hanami).toHaveBeenCalledTimes(1);
    skins.off();
  });

  it("其余错误原样抛出：限流、外置不允许、前端自己的异常", async () => {
    for (const error of [
      new IpcError("RateLimited", "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换皮肤", retry_after: 90 }),
      new IpcError("TextureUploadNotAllowed", "验证服务器不允许上传皮肤", { texture: "skin" }),
      new Error("bridge 坏了"),
    ]) {
      const done = changeSkin(YOZAKURA, { kind: "upload", draftKey: DRAFT, model: "wide" });
      ipc.pending.at(-1)?.reject(error);
      await expect(done).rejects.toBe(error);
    }
  });
});

describe("rateLimitedUntil", () => {
  const NOW = 1_800_000_000_000;

  it("带秒数时按它算，retry_after 为 null 时按默认冷却", () => {
    expect(rateLimitedUntil(new IpcError("RateLimited", "", { step: "更换皮肤", retry_after: 90 }), NOW)).toBe(NOW + 90_000);
    expect(rateLimitedUntil(new IpcError("RateLimited", "", { step: "更换皮肤", retry_after: 0 }), NOW)).toBe(NOW);
    expect(rateLimitedUntil(new IpcError("RateLimited", "", { step: "恢复默认皮肤", retry_after: null }), NOW)).toBe(NOW + SKIN_COOLDOWN_DEFAULT_MS);
    expect(SKIN_COOLDOWN_DEFAULT_MS).toBe(120_000);
  });

  it("不是 RateLimited 为 null", () => {
    expect(rateLimitedUntil(new IpcError("ServiceUnavailable", "", { step: "更换皮肤", status: 503 }), NOW)).toBeNull();
    expect(rateLimitedUntil(new Error("RateLimited"), NOW)).toBeNull();
    expect(rateLimitedUntil(null, NOW)).toBeNull();
  });

  it("detail 形状不对时抛错，不按默认冷却糊过去", () => {
    expect(() => rateLimitedUntil(new IpcError("RateLimited", ""), NOW)).toThrow("retry_after");
    expect(() => rateLimitedUntil(new IpcError("RateLimited", "", { retry_after: "90" }), NOW)).toThrow("retry_after");
    expect(() => rateLimitedUntil(new IpcError("RateLimited", "", { retry_after: -1 }), NOW)).toThrow("retry_after");
  });
});
