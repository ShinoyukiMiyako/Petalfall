import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { backupWorld, deleteWorldBackup, listInstanceContent, listWorldBackups, restoreWorldBackup } from "../instances";
import { CORE_EVENT } from "../tasks";
import { clearMockEventListeners, subscribeMockEvent } from "./events";
import { mockGameDir } from "./handlers/config";
import { acquireMockInstance, addMockWorld, MOCK_INSTALL_STEPS, MOCK_STEP_MS, setMockUnreadableBackupIndexes } from "./handlers/instances";
import { resetMocks } from "./index";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const ID = "樱花生存";
const WORLD = "New World";
const TARGET = "RLCraft";
const SOURCE = { scope: "instance", id: ID } as const;
const SHARED = { scope: "shared" } as const;

function invalidIndex(dir: string) {
  const path = `${mockGameDir()}\\.petalfall\\backups\\${dir}\\${WORLD}\\index.json`;
  return { code: "json_file_invalid", detail: { path }, message: `无法解析存档备份清单 ${path}：expected value at line 1 column 1` };
}

beforeEach(() => {
  resetMocks();
});

afterEach(() => {
  clearMockEventListeners();
  vi.useRealTimers();
});

describe("模拟后端：存档备份清单无法解析", () => {
  it("列出、备份和恢复都报告当前清单的路径，不开始打包或校验，也不改动存档和备份", async () => {
    const before = await listWorldBackups(ID, WORLD);
    const { worlds } = await listInstanceContent(ID);
    setMockUnreadableBackupIndexes([{ source: SOURCE, world: WORLD }]);
    const error = invalidIndex(`instances\\${ID}`);
    const progress = vi.fn();
    subscribeMockEvent(CORE_EVENT, progress);
    await expect(listWorldBackups(ID, WORLD)).rejects.toMatchObject(error);
    await expect(backupWorld("backup", mockGameDir(), ID, WORLD)).rejects.toMatchObject(error);
    await expect(restoreWorldBackup("restore", mockGameDir(), ID, WORLD, before.backups[0].file)).rejects.toMatchObject(error);
    await expect(restoreWorldBackup("missing", mockGameDir(), ID, WORLD, "1-auto.zip")).rejects.toMatchObject(error);
    expect(progress).not.toHaveBeenCalled();
    setMockUnreadableBackupIndexes([]);
    expect(await listWorldBackups(ID, WORLD)).toEqual(before);
    expect((await listInstanceContent(ID)).worlds).toEqual(worlds);
  });

  it("备份先确认存档存在，同一实例里别的存档不受影响", async () => {
    setMockUnreadableBackupIndexes([{ source: SOURCE, world: "已删除" }]);
    await expect(backupWorld("gone", mockGameDir(), ID, "已删除")).rejects.toMatchObject({ code: "world_not_found" });
    expect((await listWorldBackups(ID, WORLD)).backups).toHaveLength(3);
  });

  it("删除先占住实例，清单无法解析时保留备份并释放占用", async () => {
    const before = await listWorldBackups(ID, WORLD);
    const file = before.backups[0].file;
    setMockUnreadableBackupIndexes([{ source: SOURCE, world: WORLD }]);
    const hold = acquireMockInstance(ID, "renaming");
    try {
      await expect(deleteWorldBackup(ID, WORLD, file)).rejects.toMatchObject({ code: "instance_busy", detail: { id: ID, activity: "renaming" } });
    } finally {
      hold.release();
    }
    await expect(deleteWorldBackup(ID, WORLD, file)).rejects.toMatchObject(invalidIndex(`instances\\${ID}`));
    setMockUnreadableBackupIndexes([]);
    expect(await listWorldBackups(ID, WORLD)).toEqual(before);
    await deleteWorldBackup(ID, WORLD, file);
    expect((await listWorldBackups(ID, WORLD)).backups).toEqual(before.backups.slice(1));
  });

  it("从别的实例找回只读来源清单，失败后可以重试，目标同名清单损坏也能找回", async () => {
    vi.useFakeTimers();
    const [entry] = (await listWorldBackups(ID, WORLD)).backups;
    const { worlds } = await listInstanceContent(TARGET);
    const recover = () => restoreWorldBackup("recover", mockGameDir(), TARGET, WORLD, entry.file, SOURCE);
    setMockUnreadableBackupIndexes([{ source: SOURCE, world: WORLD }]);
    await expect(recover()).rejects.toMatchObject(invalidIndex(`instances\\${ID}`));
    expect((await listInstanceContent(TARGET)).worlds).toEqual(worlds);
    setMockUnreadableBackupIndexes([{ source: { scope: "instance", id: TARGET }, world: WORLD }]);
    const done = recover();
    await vi.advanceTimersByTimeAsync(MOCK_STEP_MS * (MOCK_INSTALL_STEPS + 1));
    expect(await done).toEqual({ world: WORLD, previous_in_recycle_bin: false });
    expect((await listInstanceContent(TARGET)).worlds).toContainEqual(expect.objectContaining({ dir_name: WORLD, name: entry.level_name }));
  });

  it("不隔离的实例和从共用存档找回都检查共用清单，优先于查找备份文件", async () => {
    const sharedId = "1.21.1";
    addMockWorld(sharedId, WORLD);
    setMockUnreadableBackupIndexes([{ source: SHARED, world: WORLD }]);
    const error = invalidIndex("shared");
    await expect(backupWorld("backup", mockGameDir(), sharedId, WORLD)).rejects.toMatchObject(error);
    await expect(restoreWorldBackup("restore", mockGameDir(), sharedId, WORLD, "1-auto.zip")).rejects.toMatchObject(error);
    await expect(deleteWorldBackup(sharedId, WORLD, "1-auto.zip")).rejects.toMatchObject(error);
    await expect(restoreWorldBackup("recover", mockGameDir(), ID, WORLD, "1-auto.zip", SHARED)).rejects.toMatchObject(error);
    expect((await listWorldBackups(ID, WORLD)).backups).toHaveLength(3);
  });
});
