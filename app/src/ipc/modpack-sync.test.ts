import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  checkedHistory,
  checkedPlan,
  checkedStatus,
  checkedVersions,
  clearModpackBackups,
  finishModpackUpdate,
  listModpackVersions,
  modpackSyncStatus,
  modpackUpdateHistory,
  planModpackUpdate,
  rollbackModpack,
  setModpackFollowLevel,
  updateModpack,
  type ModpackHistoryEntryDto,
  type ModpackPlanDto,
  type ModpackSyncStatusDto,
  type ModpackVersionDto,
  type PackVersionRefDto,
} from "./modpack-sync";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const V641: PackVersionRefDto = { version_id: "fo-641", version_number: "6.4.1", name: "Fabulously Optimized 6.4.1", published_at: "2026-09-01T08:00:00Z" };
const V650: PackVersionRefDto = { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", published_at: "2026-11-20T08:00:00Z" };

function status(over: Partial<ModpackSyncStatusDto> = {}): ModpackSyncStatusDto {
  return {
    ledger: "import",
    platform: "modrinth",
    project_id: "1KVo5zza",
    current: V641,
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.9" },
    pack_sha512_known: true,
    level: "prompt",
    paused: null,
    delisted: null,
    modified_versions: [],
    pending: null,
    backups: { pack: [], player_bytes: 0, total_bytes: 0 },
    rollback_target: null,
    managed_mods: [],
    ...over,
  };
}

function version(over: Partial<ModpackVersionDto["version"]> = {}): ModpackVersionDto {
  return {
    version: { version_id: "fo-650", version_number: "6.5.0", name: "Fabulously Optimized 6.5.0", release_channel: "release", date_published: "2026-11-20T08:00:00Z", game_versions: ["1.21.1"], loaders: ["fabric"], ...over },
    same_line: true,
    current: false,
    newer: true,
    modified_after_publish: false,
  };
}

function plan(over: Partial<ModpackPlanDto> = {}): ModpackPlanDto {
  return {
    from: V641,
    target: V650,
    pack_sha512: "ab".repeat(64),
    pack_bytes: 1024,
    digest: "cd".repeat(32),
    line: { from: { minecraft: "1.21.1", loader: "fabric" }, to: { minecraft: "1.21.1", loader: "fabric" }, change: "loader_version", loader_from: "0.16.9", loader_to: "0.16.10" },
    download_bytes: 4096,
    backfill: null,
    counts: { add: 1, update: 3, remove: 1, unlink: 0, adopt: 0, keep: 0, unchanged: 40 },
    added: [{ path: "mods/a.jar", file_name: "a.jar", project_id: "AAA", title: "A", provenance: "platform" }],
    updated: [],
    removed: [],
    older: [],
    bundled_changed: [],
    scripts_changed: 0,
    player_replaced: [],
    soft_kept: [],
    not_placed: [],
    disabled_kept: 0,
    disabled_maybe_reenabled: [],
    extra_mods: 0,
    recently_delisted: false,
    reasons: [{ key: "content:mods/x.jar", kind: "content", path: "mods/x.jar", rule: "mods_dir" }],
    ...over,
  };
}

function entry(over: Partial<ModpackHistoryEntryDto> = {}): ModpackHistoryEntryDto {
  return {
    id: "h1",
    at: 1_764_000_000_000,
    kind: "update",
    from: V641,
    to: V650,
    minecraft_from: "1.21.1",
    minecraft_to: "1.21.1",
    loader_from: { kind: "fabric", version: "0.16.9" },
    loader_to: { kind: "fabric", version: "0.16.10" },
    added: [],
    updated: [{ path: "mods/b.jar", project_id: "BBB", title: "B", provenance: "bundled" }],
    removed: [],
    bundled_changed: [],
    scripts_changed: 0,
    player_backed_up: [],
    soft_kept: [],
    not_placed: [],
    unlinked: [],
    disabled_maybe_reenabled: [],
    backup_ids: ["bk-1"],
    update_notes: null,
    ...over,
  };
}

/** 把一个枚举字段换成集合外的取值：校验只看取值，类型上照样要绕开。 */
function corrupt<T>(value: T, patch: (raw: Record<string, unknown>) => void): T {
  const raw = structuredClone(value) as Record<string, unknown>;
  patch(raw);
  return raw as T;
}

describe("取值校验", () => {
  it("unknown 是合法取值：状态、计划与记录里的 unknown 照常通过，原样返回", () => {
    const s = status({ ledger: "unknown", paused: "unknown", delisted: { kind: "unknown", version_id: "fo-641", seen_at: 1 }, pending: { kind: "unknown", from: null, to: V650, created_at: 1 } });
    expect(checkedStatus(s)).toBe(s);
    const p = plan({ added: [{ path: "mods/a.jar", file_name: "a.jar", project_id: null, title: null, provenance: "unknown" }] });
    expect(checkedPlan(p)).toBe(p);
    const h = [entry({ kind: "unknown", updated: [{ path: "mods/b.jar", project_id: null, title: null, provenance: "unknown" }] })];
    expect(checkedHistory(h)).toBe(h);
    expect(checkedStatus(status({ ledger: null, level: "auto" })).level).toBe("auto");
  });

  it.each<[string, () => unknown]>([
    ["跟随级别", () => checkedStatus(corrupt(status(), (r) => (r.level = "always")))],
    ["账本来源", () => checkedStatus(corrupt(status(), (r) => (r.ledger = "manual")))],
    ["暂停原因", () => checkedStatus(corrupt(status(), (r) => (r.paused = "user")))],
    ["下架信号", () => checkedStatus(status({ delisted: corrupt({ kind: "version" as const, version_id: "x", seen_at: 1 }, (r) => (r.kind = "pack")) }))],
    ["未完成的种类", () => checkedStatus(status({ pending: corrupt({ kind: "update" as const, from: null, to: V650, created_at: 1 }, (r) => (r.kind = "resume")) }))],
    ["发布通道", () => checkedVersions([version(), corrupt(version(), (r) => ((r.version as Record<string, unknown>).release_channel = "snapshot"))])],
    ["加载器", () => checkedVersions([corrupt(version(), (r) => ((r.version as Record<string, unknown>).loaders = ["fabric", "rift"]))])],
    ["版本线变化", () => checkedPlan(corrupt(plan(), (r) => ((r.line as Record<string, unknown>).change = "major")))],
    ["理由种类", () => checkedPlan(corrupt(plan(), (r) => (r.reasons = [{ key: "k", kind: "archive_header" }])))],
    ["内容理由的规则", () => checkedPlan(plan({ reasons: [corrupt({ key: "k", kind: "content" as const, path: "mods/x.jar", rule: "mods_dir" as const }, (r) => (r.rule = "pack_with_code"))] }))],
    ["计划里 Mod 的归属", () => checkedPlan(plan({ older: [corrupt({ path: "mods/a.jar", file_name: "a.jar", project_id: null, title: null, provenance: "platform" as const }, (r) => (r.provenance = "pack"))] }))],
    ["记录种类", () => checkedHistory([entry(), corrupt(entry(), (r) => (r.kind = "resume"))])],
    ["记录里 Mod 的归属", () => checkedHistory([entry({ removed: [corrupt({ path: "mods/c.jar", project_id: null, title: null, provenance: "bundled" as const }, (r) => (r.provenance = "pack"))] })])],
  ])("%s不在集合里时抛错", (_label, check) => {
    expect(check).toThrow(/不在 .* 之中/);
  });

  it("来源信号的新确认理由通过校验，平台不在集合里时抛错", () => {
    const p = plan({
      reasons: [
        {
          key: "new_dependency:modrinth:NewMod01",
          kind: "new_dependency",
          platform: "modrinth",
          project_id: "NewMod01",
          title: "Fresh Helper",
          created_at: "2026-11-28T00:00:00Z",
          downloads: 120,
        },
        {
          key: "new_uploader:user-42",
          kind: "new_uploader",
          uploader_id: "user-42",
        },
      ],
    });
    expect(checkedPlan(p)).toBe(p);
    expect(() =>
      checkedPlan(
        plan({
          reasons: [
            corrupt(
              {
                key: "new_dependency:modrinth:NewMod01",
                kind: "new_dependency" as const,
                platform: "modrinth" as const,
                project_id: "NewMod01",
                title: "Fresh Helper",
                created_at: null,
                downloads: 0,
              },
              (r) => (r.platform = "github"),
            ),
          ],
        }),
      ),
    ).toThrow(/不在 .* 之中/);
  });

  it("读命令的返回经过校验：认不出的取值不交给界面", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    vi.mocked(tauriInvoke).mockResolvedValueOnce(corrupt(status(), (r) => (r.level = "always")));
    await expect(modpackSyncStatus("优化整合包")).rejects.toThrow(/level/);
    vi.unstubAllGlobals();
  });
});

describe("Tauri 里参数键与 Rust 形参一致", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("三个任务命令：顶层键 camelCase，choices 内部为 snake_case", async () => {
    vi.mocked(tauriInvoke).mockResolvedValue(null);
    const choices = { restore_missing: [], keep_missing: ["config/a.toml"], adopt_pack: [] };
    await updateModpack({ taskId: "t-1#1", gameDir: "D:/Games/.minecraft", id: "优化整合包", versionId: "fo-650", planDigest: "cd", confirmed: ["content:mods/x.jar"], choices });
    await rollbackModpack({ taskId: "t-2#1", gameDir: "D:/Games/.minecraft", id: "优化整合包", backupId: "bk-1", allowUnlisted: true });
    await finishModpackUpdate({ taskId: "t-3#1", gameDir: "D:/Games/.minecraft", id: "优化整合包", mode: "revert" });
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["update_modpack", { taskId: "t-1#1", gameDir: "D:/Games/.minecraft", id: "优化整合包", versionId: "fo-650", planDigest: "cd", confirmed: ["content:mods/x.jar"], choices }],
      ["rollback_modpack", { taskId: "t-2#1", gameDir: "D:/Games/.minecraft", id: "优化整合包", backupId: "bk-1", allowUnlisted: true }],
      ["finish_modpack_update", { taskId: "t-3#1", gameDir: "D:/Games/.minecraft", id: "优化整合包", mode: "revert" }],
    ]);
  });

  it("读命令与写记录的命令：实例参数一律叫 id", async () => {
    vi.mocked(tauriInvoke)
      .mockResolvedValueOnce(status())
      .mockResolvedValueOnce([version()])
      .mockResolvedValueOnce(plan())
      .mockResolvedValueOnce([entry()])
      .mockResolvedValueOnce({ pack: [], player_bytes: 0, total_bytes: 0 })
      .mockResolvedValueOnce(null);
    await modpackSyncStatus("优化整合包");
    await listModpackVersions("优化整合包");
    await planModpackUpdate({ taskId: "modpack-plan-1", id: "优化整合包", versionId: "fo-650" });
    await modpackUpdateHistory("优化整合包");
    await clearModpackBackups("优化整合包", "all");
    await setModpackFollowLevel("优化整合包", "none");
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["modpack_sync_status", { id: "优化整合包" }],
      ["list_modpack_versions", { id: "优化整合包" }],
      ["plan_modpack_update", { taskId: "modpack-plan-1", id: "优化整合包", versionId: "fo-650" }],
      ["modpack_update_history", { id: "优化整合包" }],
      ["clear_modpack_backups", { id: "优化整合包", which: "all" }],
      ["set_modpack_follow_level", { id: "优化整合包", level: "none" }],
    ]);
  });
});
