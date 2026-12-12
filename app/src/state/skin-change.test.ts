// @vitest-environment jsdom
import { act, createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "../ipc/errors";
import type { SkinChangeDto } from "../ipc/skins";
import { render } from "../test/dom";
import { describeError, errorDetail } from "./errors";
import { resources } from "./resource";
import { changeSkin, rateLimitedUntil, SKIN_COOLDOWN_DEFAULT_MS, skinFileRejectionOf, useSkinChanging, useSkinCooldownUntil } from "./skin-change";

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
const KUMO = "c4d5e6f7a8b94c0d8e1f2a3b4c5d6e7f";
const NOW = 1_800_000_000_000;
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

/** 挂一个读 useSkinCooldownUntil 的组件，返回它每次渲染看到的到期时刻。 */
function watchCooldown(uuid: string): (number | null)[] {
  const seen: (number | null)[] = [];
  function Probe() {
    seen.push(useSkinCooldownUntil(uuid));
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
  vi.restoreAllMocks();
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

  it("服务器故障：正文说皮肤服务，错误码与后端原文照留在「复制错误信息」里", async () => {
    const done = changeSkin(HANAMI, { kind: "reset" });
    ipc.pending[0].reject(new IpcError("ServiceUnavailable", "登录服务暂时不可用（恢复默认皮肤：HTTP 503）", { step: "恢复默认皮肤", status: 503 }));
    const error = await done.catch((e: unknown) => e);
    expect(describeError(error)).toBe("皮肤服务暂时不可用，请稍后重试");
    expect(errorDetail(error)).toBe('IpcError(ServiceUnavailable): 登录服务暂时不可用（恢复默认皮肤：HTTP 503）\n详情：{"step":"恢复默认皮肤","status":503}');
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

  it("限流时记下这个账户的冷却到期时刻、错误照样抛出；别的账户不受影响，换成功一次即清掉", async () => {
    vi.spyOn(Date, "now").mockReturnValue(NOW);
    const hanami = watchCooldown(HANAMI);
    const kumo = watchCooldown(KUMO);
    expect(hanami.at(-1)).toBeNull();
    const limited = new IpcError("RateLimited", "更换皮肤的请求过于频繁，服务器暂时拒绝，请稍后重试", { step: "更换皮肤", retry_after: 90 });

    let done!: Promise<unknown>;
    await act(async () => {
      done = changeSkin(HANAMI, { kind: "upload", draftKey: DRAFT, model: "wide" });
    });
    await act(async () => {
      ipc.pending[0].reject(limited);
      await expect(done).rejects.toBe(limited);
    });
    expect(hanami.at(-1)).toBe(NOW + 90_000);
    expect(kumo.at(-1)).toBeNull();

    await act(async () => {
      done = changeSkin(HANAMI, { kind: "reset" });
    });
    await act(async () => {
      ipc.pending[1].resolve(CHANGED);
      await done;
    });
    expect(hanami.at(-1)).toBeNull();
    expect(kumo.at(-1)).toBeNull();
  });
});

describe("skinFileRejectionOf", () => {
  const pathError = (detail: Record<string, unknown>) => new IpcError("invalid_argument", "后端原文", { field: "path", ...detail });

  it("图片本身不能用的五种原因，bad_size 另带宽高", () => {
    for (const reason of ["unreadable", "too_large", "unsupported_format", "decode_failed"] as const) {
      expect(skinFileRejectionOf(pathError({ reason }))).toEqual({ reason });
    }
    expect(skinFileRejectionOf(pathError({ reason: "bad_size", width: 128, height: 64 }))).toEqual({ reason: "bad_size", width: 128, height: 64 });
  });

  it("别的错误为 null：not_absolute、别的字段、重新编码失败、不是参数错误", () => {
    expect(skinFileRejectionOf(pathError({ reason: "not_absolute" }))).toBeNull();
    expect(skinFileRejectionOf(new IpcError("invalid_argument", "x", { field: "draftKey", reason: "unknown_draft" }))).toBeNull();
    expect(skinFileRejectionOf(new IpcError("internal", "x", { reason: "encode_failed" }))).toBeNull();
    expect(skinFileRejectionOf(new IpcError("Http", "x", { field: "path", reason: "unreadable" }))).toBeNull();
    expect(skinFileRejectionOf(new Error("x"))).toBeNull();
  });

  it("bad_size 缺宽高是契约破坏，抛错", () => {
    expect(() => skinFileRejectionOf(pathError({ reason: "bad_size" }))).toThrow("bad_size 的 detail 缺少宽高");
  });
});

describe("rateLimitedUntil", () => {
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
