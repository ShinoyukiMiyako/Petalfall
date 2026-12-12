import { describe, expect, it } from "vitest";
import { sameRoute, type DiscoverSubscribe, type Route } from "./route";

const SUB_AUTO: DiscoverSubscribe = {
  url: "https://modrinth.com/modpack/fabulously-optimized",
  versionId: null,
  packHash: null,
  follow: "auto",
};

describe("sameRoute 覆盖订阅路由字段", () => {
  it("library 路由按 subscribe 比较", () => {
    const plain: Route = { page: "library" };
    const withUrl: Route = { page: "library", subscribe: "https://modrinth.com/modpack/fo" };
    const withOther: Route = { page: "library", subscribe: "https://modrinth.com/modpack/other" };

    expect(sameRoute(plain, { page: "library" })).toBe(true);
    expect(sameRoute(plain, withUrl)).toBe(false);
    expect(sameRoute(withUrl, { page: "library", subscribe: "https://modrinth.com/modpack/fo" })).toBe(true);
    expect(sameRoute(withUrl, withOther)).toBe(false);
  });

  it("discover 路由按 subscribe 上下文逐字段比较", () => {
    const base: Route = { page: "discover", open: { platform: "modrinth", projectId: "1KVo5zza" } };
    const a: Route = { ...base, subscribe: SUB_AUTO };
    const sameAsA: Route = { ...base, subscribe: { ...SUB_AUTO } };
    const diffVersion: Route = { ...base, subscribe: { ...SUB_AUTO, versionId: "fo-641" } };
    const diffHash: Route = { ...base, subscribe: { ...SUB_AUTO, packHash: "0123456789abcdef0123456789abcdef" } };
    const diffFollow: Route = { ...base, subscribe: { ...SUB_AUTO, follow: "prompt" } };

    expect(sameRoute(base, a)).toBe(false);
    expect(sameRoute(a, sameAsA)).toBe(true);
    expect(sameRoute(a, diffVersion)).toBe(false);
    expect(sameRoute(a, diffHash)).toBe(false);
    expect(sameRoute(a, diffFollow)).toBe(false);
  });
});
