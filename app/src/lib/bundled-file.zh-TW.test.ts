import { expect, it } from "vitest";
import { BundledFileError } from "./bundled-file";

it("繁体界面读不出文件时，整句带称呼，原因单独一份不带称呼", () => {
  const error = new BundledFileError("assetLicense", { kind: "status", url: "/LICENSE-ASSETS.md", status: 503 });
  expect(error.reason).toBe("/LICENSE-ASSETS.md 傳回 503");
  expect(error.message).toBe("無法讀取素材授權：/LICENSE-ASSETS.md 傳回 503");
});
