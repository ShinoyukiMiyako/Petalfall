// 自托管签名整合包订阅的假后端：订阅成功的实例带两条早先的更新记录，都留着服主为那一版写的更新说明。
import { beforeEach, expect, it, vi } from "vitest";
import { modpackUpdateHistory } from "../modpack-sync";
import { previewSignedSubscription, subscribeSigned } from "../pack-signed";
import { resetMocks } from ".";
import { mockGameDir } from "./handlers/config";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const LINK = "https://pack.lotus.example.org/manifest.json#petalfall-key=RWQf6LRCGA9i53mlYecO4IzT51TGPpvWucNSCh1CBM0QTaLn73Y7GFO3";

beforeEach(() => {
  resetMocks();
});

it("订阅后的更新记录新的在前，较新的一条更新到订阅的这一版并带它的更新说明", async () => {
  const preview = await previewSignedSubscription(LINK);
  const { instance_id } = await subscribeSigned({ taskId: "t-sub", gameDir: mockGameDir(), link: LINK, digest: preview.digest, name: null, groups: ["cosmetics"], pinServers: [], mode: "auto" });
  const history = await modpackUpdateHistory(instance_id);
  expect(history.map((e) => [e.kind, e.from?.version_number, e.to.version_id, e.to.version_number])).toEqual([
    ["update", "1.4.1", "signed-1-12", "1.4.2"],
    ["update", "1.4.0", "signed-1-11", "1.4.1"],
  ]);
  expect(history[0].update_notes).toBe(preview.release.notes);
  expect(history[1].update_notes).toBe("修复联机时刷怪笼不刷怪的问题\n\n新手礼包增加一组火把");
  expect(history[0].at).toBeGreaterThan(history[1].at);
});
