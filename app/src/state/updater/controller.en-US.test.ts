import { beforeEach, expect, it, vi } from "vitest";
import { IpcError } from "../../ipc/errors";
import { UpdaterController, type UpdaterPort } from "./controller";
import type { UpdateInfo } from "./machine";

const UPDATE: UpdateInfo = { version: "1.4.0", current_version: "1.3.2", notes: null, date: null, channel: "stable", switch: false };

const unused = () => Promise.reject(new Error("这个用例不该调到"));

/** 检查到 UPDATE、下载以 error 失败之后留下的原文。 */
async function failureReason(error: IpcError): Promise<string> {
  const port: UpdaterPort = {
    check: async () => UPDATE,
    download: () => Promise.reject(error),
    cancel: unused,
    install: unused,
    setInstallOnExit: unused,
    setChannel: unused,
    prepareSwitch: unused,
    downloadSwitch: unused,
    cancelSwitch: unused,
  };
  const controller = new UpdaterController(port);
  await controller.check();
  await controller.download();
  const { phase } = controller.getState();
  if (phase.kind !== "download_failed") throw new Error(`下载失败后停在 ${phase.kind}`);
  return phase.reason;
}

beforeEach(() => {
  vi.spyOn(console, "error").mockImplementation(() => undefined);
});

it("英文界面：启动器自己判定的几种原因按英文写，不露出后端的简体原文", async () => {
  const stalled = { source: "cn", failure: "timeout", message: "下载长时间无进展，已中止", own_reason: { kind: "stalled" } };
  const oversized = { source: "hk", failure: "too_large", message: "下载的数据超过清单声明的 22846361 字节，已中止", own_reason: { kind: "over_declared_size", limit: 22_846_361 } };
  const capped = { source: "global", failure: "too_large", message: "下载的数据超过更新包大小的硬上限 268435456 字节，已中止", own_reason: { kind: "over_hard_limit", limit: 268_435_456 } };
  const plugin = { source: "github", failure: "http", message: "404 Not Found" };
  expect(await failureReason(new IpcError("update_download_failed", "x", { sources: [stalled, oversized, capped, plugin] }))).toBe(
    [
      "cn: The download made no progress for too long, so it was stopped",
      "hk: The download exceeded the 21.8 MB stated in the update manifest, so it was stopped",
      "global: The download exceeded the 256 MB limit for update packages, so it was stopped",
      "github: 404 Not Found",
    ].join("\n"),
  );
  const url = "http://github.com/owner/repo/pkg.exe";
  const rejected = { source: "default", failure: "other", message: `清单中的下载地址 ${url} 未通过校验：地址不是 https`, own_reason: { kind: "url_rejected", url, reason: "not_https" } };
  expect(await failureReason(new IpcError("update_download_failed", rejected.message, { sources: [rejected] }))).toBe(
    `The download address in the update manifest (${url}) was rejected: it doesn't use HTTPS`,
  );
});

it("英文界面：更新插件的失败原文照写不翻，一行一个源，源名后面是半角冒号", async () => {
  const sources = [
    { source: "cn", failure: "connect", message: "error sending request" },
    { source: "hk", failure: "timeout", message: "operation timed out" },
  ];
  expect(await failureReason(new IpcError("update_download_failed", "cn：error sending request\nhk：operation timed out", { network: "connect", sources }))).toBe(
    "cn: error sending request\nhk: operation timed out",
  );
  expect(await failureReason(new IpcError("update_download_failed", "error sending request", { network: "connect", sources: [sources[0]] }))).toBe("error sending request");
});
