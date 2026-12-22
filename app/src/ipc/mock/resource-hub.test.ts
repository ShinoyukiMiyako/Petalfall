import { beforeEach, describe, expect, it } from "vitest";
import type { InstanceDto } from "../instances";
import type { GlobalScreenshotListDto } from "../resource-hub";
import type { ScreenshotDto } from "../screenshots";
import { mockInvoke, resetMocks } from ".";

beforeEach(() => resetMocks());

const allShots = async () => (await mockInvoke<GlobalScreenshotListDto>("list_all_screenshots")).items;
const shotsOf = async (id: string) => (await mockInvoke<ScreenshotDto[]>("list_screenshots", { id })).map((s) => s.file_name);

/** 不隔离、共用游戏目录的实例。 */
async function sharing(): Promise<string[]> {
  const list = await mockInvoke<InstanceDto[]>("list_instances");
  return list
    .filter((i) => i.status === "ready" && i.settings_error === null && i.isolated === false)
    .map((i) => i.id)
    .sort();
}

describe("资源库的截图归属", () => {
  it("不隔离的实例共用游戏目录下的截图：只列一次，归属写全并标共用；隔离实例的不标", async () => {
    const ids = await sharing();
    expect(ids.length).toBeGreaterThan(1);

    const items = await allShots();
    expect(items.filter((s) => s.shared).map((s) => [s.file_name, s.instance_ids])).toEqual([["2026-12-18_19.30.00.png", ids]]);
    const own = items.filter((s) => !s.shared);
    expect(own).toHaveLength(30);
    expect(new Set(own.flatMap((s) => s.instance_ids))).toEqual(new Set(["樱花生存"]));
  });

  it("共用的截图从任一归属实例都能定位，移走后各实例与资源库里都不再有", async () => {
    const [first, second] = await sharing();
    const [shot] = (await allShots()).filter((s) => s.shared);
    expect(await shotsOf(first)).toEqual([shot.file_name]);
    expect(await shotsOf(second)).toEqual([shot.file_name]);
    await mockInvoke("reveal_global_screenshot", { instanceId: first, fileName: shot.file_name });

    expect(await mockInvoke("trash_global_screenshots", { items: [{ instance_id: first, file_name: shot.file_name }] })).toBe(1);
    expect(await shotsOf(second)).toEqual([]);
    expect((await allShots()).filter((s) => s.shared)).toEqual([]);
  });
});
