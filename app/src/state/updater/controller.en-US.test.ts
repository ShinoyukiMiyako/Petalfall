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

it("英文界面：各源的失败原文照写不翻，一行一个源，源名后面是半角冒号", async () => {
  const sources = [
    { source: "cn", failure: "connect", message: "error sending request" },
    { source: "hk", failure: "timeout", message: "operation timed out" },
  ];
  expect(await failureReason(new IpcError("update_download_failed", "cn：error sending request\nhk：operation timed out", { network: "connect", sources }))).toBe(
    "cn: error sending request\nhk: operation timed out",
  );
  expect(await failureReason(new IpcError("update_download_failed", "error sending request", { network: "connect", sources: [sources[0]] }))).toBe("error sending request");
});
