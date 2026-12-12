import { expect, it } from "vitest";
import type { ManifestWire } from "../ipc/instances";
import { manifestFromWire } from "./game-versions";

it("版本清单：加载器拉不到、清单退回缓存的原因按错误码写成英文，后端的中文正文不露出来", () => {
  const wire: ManifestWire = {
    latest: { release: "1.21.1", snapshot: "24w14a" },
    versions: [],
    loader_errors: [{ loader: "forge", code: "install_failed", message: "Forge 版本列表 在全部 2 个下载源上都失败：……", detail: { stage: "metadata" } }],
    stale_since: 7,
    fetch_error: { code: "install_failed", message: "版本清单 在全部 2 个下载源上都失败：……", detail: { stage: "metadata", network: "connect" } },
  };
  expect(manifestFromWire(wire)).toEqual({
    ...wire,
    loader_errors: [{ loader: "forge", message: "The download source didn't return a usable response." }],
    fetch_error: "Couldn't connect to the download source.",
  });
});
