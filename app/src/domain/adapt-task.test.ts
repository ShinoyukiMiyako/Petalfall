import { describe, expect, it } from "vitest";
import { installPhasesFromDto, taskFromRecord, taskToRecord } from "./adapt";
import { INSTALL_PHASES } from "./types";

describe("任务的适配：分步任务的步骤表", () => {
  it("认识的键原样进来，顺序不变；空表也照收", () => {
    expect(installPhasesFromDto(["metadata", "downloads"])).toEqual(["metadata", "downloads"]);
    expect(installPhasesFromDto([...INSTALL_PHASES].reverse())).toEqual([...INSTALL_PHASES].reverse());
    expect(installPhasesFromDto([])).toEqual([]);
  });

  it("表里有一个不认识的键就整张拒绝，不跳过它接着算第几步", () => {
    expect(() => installPhasesFromDto(["metadata", "bogus"])).toThrow("未知的安装步骤：bogus");
    expect(() => installPhasesFromDto(["Metadata"])).toThrow("未知的安装步骤：Metadata");
  });
});

describe("任务的适配：任务日志", () => {
  it("当前在哪一步不写进日志，读回的任务没有步骤", () => {
    const record = {
      id: "t1",
      kind: "game" as const,
      title: "安装 1.21.1",
      detail: "新实例「生存」",
      instance_id: "生存",
      status: "running" as const,
      progress: 0.4,
      bytes: 25_000_000,
      total_bytes: 50_000_000,
      done_bytes: 25_035_014,
      transferred_bytes: 25_035_014,
      speed_bps: 0,
      started_at: 1,
      paused_ms: 0,
      attempt: 1,
      error: null,
      created_at: 0,
      finished_at: null,
      spec: { command: "install_version", args: { id: "1.21.1", targetName: "生存" } },
      game_dir: "D:\\Games\\.minecraft",
    };
    const task = { ...taskFromRecord(record), phase: { plan: ["metadata", "downloads"] as const, index: 1, batch: { id: null, total: 40, totalBytes: 50_000_000 }, fraction: 0.5 } };
    expect(taskToRecord(task)).toEqual(record);
    expect(taskFromRecord(record).phase).toBeNull();
  });

  it("发起时的游戏目录原样往返；较早的日志没有这一项读成 null（不拿别的目录补），写回仍是 null；类型不对按日志坏了报错", () => {
    const record = {
      id: "t1",
      kind: "world_backup" as const,
      title: "备份「新的世界」",
      detail: "「生存」",
      instance_id: "生存",
      status: "failed" as const,
      progress: 0,
      bytes: 0,
      total_bytes: null,
      speed_bps: 0,
      attempt: 1,
      error: { code: "io", message: "磁盘满了" },
      created_at: 0,
      finished_at: 1,
      spec: { command: "backup_world", args: { id: "生存", world: "新的世界" } },
    };
    expect(taskFromRecord({ ...record, game_dir: "E:\\HMCL\\.minecraft" }).gameDir).toBe("E:\\HMCL\\.minecraft");
    const old = taskFromRecord(record);
    expect(old.gameDir).toBeNull();
    expect(taskToRecord(old).game_dir).toBeNull();
    expect(taskFromRecord({ ...record, game_dir: null }).gameDir).toBeNull();
    expect(() => taskFromRecord({ ...record, game_dir: 42 as never })).toThrow("任务 t1 的 game_dir 应为字符串或 null");
  });

  describe("复制与升级的种类写进日志时折成旧种类，读回时按命令认回", () => {
    const base = {
      id: "t2",
      title: "复制「生存」",
      detail: "新实例「生存 副本」",
      instance_id: "生存",
      status: "done" as const,
      progress: 1,
      bytes: 0,
      total_bytes: null,
      done_bytes: 0,
      transferred_bytes: null,
      speed_bps: 0,
      started_at: 1,
      paused_ms: 0,
      attempt: 1,
      error: null,
      created_at: 0,
      finished_at: 2,
      game_dir: "D:\\Games\\.minecraft",
    };
    const clone = { ...base, kind: "instance_move" as const, spec: { command: "clone_instance", args: { id: "生存", newName: "生存 副本" } } };
    const upgrade = {
      ...base,
      kind: "repair" as const,
      spec: { command: "upgrade_instance", args: { id: "生存", target: { mc_version: "1.21.1", loader: "fabric", loader_version: null }, migrations: [], disable: [], backupWorlds: true } },
    };

    it("复制写成 instance_move、升级写成 repair，旧版本照常读得出来", () => {
      expect(taskToRecord({ ...taskFromRecord(clone), kind: "instance_clone" }).kind).toBe("instance_move");
      expect(taskToRecord({ ...taskFromRecord(upgrade), kind: "instance_upgrade" }).kind).toBe("repair");
    });

    it("读回时按命令认回新种类，往返后记录逐项不变", () => {
      expect(taskFromRecord(clone).kind).toBe("instance_clone");
      expect(taskFromRecord(upgrade).kind).toBe("instance_upgrade");
      expect(taskToRecord(taskFromRecord(clone))).toEqual(clone);
      expect(taskToRecord(taskFromRecord(upgrade))).toEqual(upgrade);
    });

    it("导入存档写成 world_restore、复制存档写成 world_backup，读回时按命令认回", () => {
      const imported = { ...base, kind: "world_restore" as const, spec: { command: "import_worlds", args: { id: "生存", source: "D:\\maps.zip", worlds: ["maps/Sky"] } } };
      const copied = { ...base, kind: "world_backup" as const, spec: { command: "copy_worlds", args: { id: "生存", worlds: ["w1"], target: "创造" } } };
      expect(taskFromRecord(imported).kind).toBe("world_import");
      expect(taskFromRecord(copied).kind).toBe("world_copy");
      expect(taskToRecord(taskFromRecord(imported))).toEqual(imported);
      expect(taskToRecord(taskFromRecord(copied))).toEqual(copied);
    });

    it("安装地图与另存地图写成 world_restore，读回时认回地图；同两条命令上别的资源照旧", () => {
      const install = { ...base, kind: "world_restore" as const, spec: { command: "install_resource", args: { versionId: "生存", resourceType: "world", world: null } } };
      const save = { ...base, kind: "world_restore" as const, spec: { command: "save_resource_file", args: { folder: "D:\\地图" } } };
      const pack = { ...base, kind: "datapack" as const, spec: { command: "install_resource", args: { versionId: "生存", resourceType: "data_pack", world: "w1" } } };
      for (const record of [install, save]) {
        expect(taskFromRecord(record).kind).toBe("world");
        expect(taskToRecord(taskFromRecord(record))).toEqual(record);
      }
      expect(taskFromRecord(pack).kind).toBe("datapack");
      expect(taskToRecord(taskFromRecord(pack))).toEqual(pack);
    });

    it("别的命令不折叠：移动与补全的种类原样往返", () => {
      const move = { ...base, kind: "instance_move" as const, spec: { command: "move_instance", args: { id: "生存", targetDir: "E:\\MC" } } };
      expect(taskFromRecord(move).kind).toBe("instance_move");
      expect(taskToRecord(taskFromRecord(move)).kind).toBe("instance_move");
    });

    it("命令与记录里的种类对不上是契约破了，抛错而不是猜", () => {
      expect(() => taskFromRecord({ ...clone, kind: "repair" })).toThrow("任务 t2 的命令 clone_instance 应记为种类 instance_move，日志里却是 repair");
      expect(() => taskFromRecord({ ...upgrade, kind: "instance_upgrade" })).toThrow("任务 t2 的命令 upgrade_instance 应记为种类 repair，日志里却是 instance_upgrade");
    });
  });
});
