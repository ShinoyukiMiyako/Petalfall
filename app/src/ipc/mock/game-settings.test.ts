// 「应用游戏设置」的假后端：有没有游戏设置、服务器列表能不能读是单列的模拟事实，没设过时按有没有进过游戏推断。
import { beforeEach, describe, expect, it, vi } from "vitest";
import { applyGameSettings, gameSettingsBackup, gameSettingsPlan } from "../game-settings";
import { resetMocks } from ".";
import { setMockGameSettingsFacts } from "./handlers/game-settings";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

/** 种子里进过游戏的实例。 */
const PLAYED = "1.21";
/** 种子里隔离、没进过游戏的实例。 */
const FRESH = "RLCraft";

beforeEach(() => {
  resetMocks();
});

describe("game_settings_plan", () => {
  it("没设过时：进过游戏的四部分都可带，没进过的一部分都没有，服务器列表都读得出", async () => {
    expect(await gameSettingsPlan(PLAYED)).toMatchObject({ parts: ["keys", "video", "sound", "servers"], servers_unreadable: false });
    expect(await gameSettingsPlan(FRESH)).toMatchObject({ parts: [], servers_unreadable: false });
  });

  it("服务器列表读不出时只是它不可带，别的部分照常；没给的一项保持原样，传 null 回到默认", async () => {
    setMockGameSettingsFacts(FRESH, { hasSettings: true });
    expect(await gameSettingsPlan(FRESH)).toMatchObject({ parts: ["keys", "video", "sound", "servers"], servers_unreadable: false });
    setMockGameSettingsFacts(FRESH, { serversUnreadable: true });
    expect(await gameSettingsPlan(FRESH)).toMatchObject({ parts: ["keys", "video", "sound"], servers_unreadable: true });

    setMockGameSettingsFacts(PLAYED, { hasSettings: false });
    expect(await gameSettingsPlan(PLAYED)).toMatchObject({ parts: [], servers_unreadable: false });

    setMockGameSettingsFacts(FRESH, null);
    expect(await gameSettingsPlan(FRESH)).toMatchObject({ parts: [], servers_unreadable: false });
    resetMocks();
    expect(await gameSettingsPlan(PLAYED)).toMatchObject({ parts: ["keys", "video", "sound", "servers"] });
  });
});

describe("apply_game_settings", () => {
  /** 种子里隔离的另一个实例。 */
  const OTHER = "1.20.1-Fabric";

  it("选了服务器列表而某个目标的列表读不出时报 server_list_invalid，带它的路径，哪个目标都不写", async () => {
    setMockGameSettingsFacts(FRESH, { serversUnreadable: true });
    await expect(applyGameSettings(PLAYED, [OTHER, FRESH], ["video", "servers"])).rejects.toMatchObject({
      code: "server_list_invalid",
      detail: { path: "D:\\Games\\Launcher\\.minecraft\\versions\\RLCraft\\servers.dat" },
    });
    expect(await gameSettingsBackup(OTHER)).toBeNull();
    expect(await gameSettingsBackup(FRESH)).toBeNull();

    // 没选服务器列表时不看它
    expect(await applyGameSettings(PLAYED, [OTHER, FRESH], ["video"])).toMatchObject({ changed: [OTHER, FRESH] });
  });

  it("来源的列表读不出时同样拒绝，路径是共用目录里的那一份", async () => {
    setMockGameSettingsFacts(PLAYED, { serversUnreadable: true });
    await expect(applyGameSettings(PLAYED, [FRESH], ["servers"])).rejects.toMatchObject({
      code: "server_list_invalid",
      detail: { path: "D:\\Games\\Launcher\\.minecraft\\servers.dat" },
    });
    expect(await gameSettingsBackup(FRESH)).toBeNull();
  });
});
