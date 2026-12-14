import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "./errors";
import { updateConfig } from "./config";
import { resetMocks } from "./mock";
import { mockGameDir } from "./mock/handlers/config";
import { setMockGateVerdict, setMockRevocationStatus } from "./mock/handlers/pack-gate";
import { makeMockSignedStatus, MOCK_SIGNED_GROUPS, setMockSignedStatus } from "./mock/handlers/pack-signed-card";
import { installModpack, type ModpackSource } from "./modpack";
import {
  PACK_HASH_MISMATCH,
  PACK_LINK_INVALID,
  PACK_PREVIEW_STALE,
  PACK_REVOKED,
  PACK_UPDATES_SUSPENDED,
  autoFollowPreview,
  detachModpack,
  enableAutoFollow,
  packGateAcknowledgeTakedown,
  packGateCheck,
  packGateForgetUnreachable,
  packGatePrefetch,
  packVersionLink,
  resolvePackLink,
  revocationStatus,
  setAutoFollowDelay,
  type PackGateVerdictDto,
} from "./pack-gate";
import { setSignedGroups, setSignedMode } from "./pack-signed";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({ listen: vi.fn() }));

const HASH_PREFIX = "0123456789abcdef0123456789abcdef";

beforeEach(() => {
  vi.clearAllMocks();
  resetMocks();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("Tauri 里命令名与参数键与后端形参一致", () => {
  beforeEach(() => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
  });

  it("11 条新命令按 snake_case 命令名与 camelCase 顶层参数转发", async () => {
    vi.mocked(tauriInvoke).mockResolvedValue(null);
    await packGateCheck("优化整合包", "full");
    await packGatePrefetch(["优化整合包"]);
    await packGatePrefetch(null);
    await packGateForgetUnreachable();
    await packGateAcknowledgeTakedown("优化整合包");
    await revocationStatus();
    await resolvePackLink("https://modrinth.com/modpack/fabulously-optimized");
    await packVersionLink("优化整合包");
    await autoFollowPreview("优化整合包");
    await enableAutoFollow("优化整合包", "digest-1", true);
    await setAutoFollowDelay("优化整合包", false);
    await detachModpack("优化整合包");

    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["pack_gate_check", { id: "优化整合包", mode: "full" }],
      ["pack_gate_prefetch", { ids: ["优化整合包"] }],
      ["pack_gate_prefetch", { ids: null }],
      ["pack_gate_forget_unreachable", undefined],
      ["pack_gate_acknowledge_takedown", { id: "优化整合包" }],
      ["revocation_status", undefined],
      ["resolve_pack_link", { url: "https://modrinth.com/modpack/fabulously-optimized" }],
      ["pack_version_link", { id: "优化整合包" }],
      ["auto_follow_preview", { id: "优化整合包" }],
      ["enable_auto_follow", { id: "优化整合包", digest: "digest-1", delay24h: true }],
      ["set_auto_follow_delay", { id: "优化整合包", delay24h: false }],
      ["detach_modpack", { id: "优化整合包" }],
    ]);
  });

  it("installModpack 传入非空 expectedPackHash 时原样带上，省略或为 null 时不带该键", async () => {
    vi.mocked(tauriInvoke).mockResolvedValue(null);
    const source: ModpackSource = { kind: "platform", platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-641" };
    await installModpack("t-1", mockGameDir(), source, null, []);
    await installModpack("t-2", mockGameDir(), source, null, [], HASH_PREFIX);
    expect(vi.mocked(tauriInvoke).mock.calls).toEqual([
      ["install_modpack", { taskId: "t-1", gameDir: mockGameDir(), source, name: null, excludedOptional: [] }],
      ["install_modpack", { taskId: "t-2", gameDir: mockGameDir(), source, name: null, excludedOptional: [], expectedPackHash: HASH_PREFIX }],
    ]);
  });

  it("错误码常量与约定字符串一致", () => {
    expect([PACK_LINK_INVALID, PACK_HASH_MISMATCH, PACK_UPDATES_SUSPENDED, PACK_PREVIEW_STALE, PACK_REVOKED]).toEqual([
      "pack_link_invalid",
      "pack_hash_mismatch",
      "pack_updates_suspended",
      "pack_preview_stale",
      "pack_revoked",
    ]);
  });
});

describe("假后端默认行为与测试钩子", () => {
  it("pack_gate_check 默认放行，可用 setMockGateVerdict 按实例覆写并在 resetMocks 后复位", async () => {
    expect(await packGateCheck("pack-a", "full")).toEqual({ kind: "proceed", notice: null });
    const blocked: PackGateVerdictDto = { kind: "blocked", cause: { kind: "revoked_project" }, can_roll_back: false };
    setMockGateVerdict("pack-a", blocked);
    expect(await packGateCheck("pack-a", "local_only")).toEqual(blocked);
    expect(await packGateCheck("pack-b", "full")).toEqual({ kind: "proceed", notice: null });
    resetMocks();
    expect(await packGateCheck("pack-a", "full")).toEqual({ kind: "proceed", notice: null });
  });

  it("清单地址含 restricted 的签名档：有新版本且设置关着时返回 restricted_files_disabled，计数含选中组；开启设置后照常更新", async () => {
    const id = "莲华受限服";
    const pending = {
      manifest_url: "https://restricted.lotus.example.org/manifest.json",
      groups: MOCK_SIGNED_GROUPS.map((g) => ({ ...g, restricted_files: g.id === "shaders" ? 1 : 4 })),
      selected_groups: ["shaders"],
      seen_serial: 13,
      state: "update_available" as const,
    };
    setMockSignedStatus(id, makeMockSignedStatus(pending));
    expect(await packGateCheck(id, "full")).toMatchObject({
      kind: "confirm",
      signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 3 }, notices: [] },
    });
    // 仅本地检查不联网、不同步，不判这一项
    expect(await packGateCheck(id, "local_only")).toMatchObject({ signed: { block: null } });

    await updateConfig({ downloadRestrictedCurseforgeFiles: true });
    expect(await packGateCheck(id, "full")).toMatchObject({ kind: "update", signed: { confirm: [], block: null, notices: [] } });

    // 已是最新版时没有内容要同步，设置关着也放行
    await updateConfig({ downloadRestrictedCurseforgeFiles: false });
    setMockSignedStatus(id, makeMockSignedStatus({ ...pending, seen_serial: 12, state: "ok" }));
    expect(await packGateCheck(id, "full")).toEqual({ kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } });

    // 清单地址不含 restricted 的签名档有新版本时也不拦
    setMockSignedStatus("普通签名服", makeMockSignedStatus({ seen_serial: 13, state: "update_available" }));
    expect(await packGateCheck("普通签名服", "full")).toMatchObject({ kind: "update" });
  });

  it("清单地址含 http-only 的签名档：有新版本时返回 http_only_downloads 拦截项，不弹主机确认；仅本地检查不判", async () => {
    const id = "莲华明文服";
    setMockSignedStatus(
      id,
      makeMockSignedStatus({ manifest_url: "https://http-only.lotus.example.org/manifest.json", seen_serial: 13, state: "update_available" }),
    );
    expect(await packGateCheck(id, "full")).toMatchObject({
      kind: "confirm",
      plan_digest: "",
      signed: { confirm: [], block: { kind: "http_only_downloads", path: "mods/lotus-tweaks-1.2.0.jar" }, notices: [] },
    });
    expect(await packGateCheck(id, "local_only")).toMatchObject({ signed: { block: null } });
  });

  it("迁址的签名档：联网检查先要确认新的清单主机，同时提示迁址；先问模式另带这一版；仅本地检查照常放行", async () => {
    const id = "莲华迁址服";
    setMockSignedStatus(id, makeMockSignedStatus({ state: "moved", seen_serial: 13, seen_version: "1.5.0" }));
    expect(await packGateCheck(id, "full")).toEqual({
      kind: "confirm",
      version_id: "signed-1-13",
      version_label: "1.5.0",
      plan_digest: "signed-digest-13",
      reasons: [],
      summary: expect.objectContaining({ added: [], updated: [], removed: [] }),
      signed: {
        confirm: [{ kind: "new_hosts", hosts: [{ host: "new.lotus.example.org", encrypted: true, lan: false, role: "manifest" }] }],
        block: null,
        notices: [{ kind: "moved", to: "https://new.lotus.example.org/manifest.json" }],
        update_notes: null,
      },
    });
    expect(await packGateCheck(id, "local_only")).toEqual({ kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } });

    await setSignedMode(id, "ask");
    expect(await packGateCheck(id, "full")).toMatchObject({
      kind: "confirm",
      signed: { confirm: [{ kind: "new_hosts" }, { kind: "ask_mode", serial: 13, version: "1.5.0" }] },
    });
  });

  it("仅本地检查：过期、停服、有新版本都直接放行且不带提示；签名者被吊销时照样拦下", async () => {
    const bare = { kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [], update_notes: null } };
    setMockSignedStatus("莲华过期服", makeMockSignedStatus({ state: "expired" }));
    setMockSignedStatus("莲华停服", makeMockSignedStatus({ state: "retired" }));
    setMockSignedStatus("莲华自动服", makeMockSignedStatus({ seen_serial: 13, state: "update_available", update_notes: "新版说明" }));
    setMockSignedStatus("莲华先问服", makeMockSignedStatus({ mode: "ask", seen_serial: 13, state: "update_available" }));
    for (const id of ["莲华过期服", "莲华停服", "莲华自动服", "莲华先问服"]) {
      expect(await packGateCheck(id, "local_only")).toEqual(bare);
    }
    // 联网检查照旧：过期带提示，有新版本排更新
    expect(await packGateCheck("莲华过期服", "full")).toMatchObject({ kind: "proceed", signed: { notices: [{ kind: "expired" }] } });
    expect(await packGateCheck("莲华自动服", "full")).toMatchObject({ kind: "update", version_id: "signed-1-13" });

    setMockSignedStatus("莲华吊销服", makeMockSignedStatus({ state: "signer_revoked" }));
    expect(await packGateCheck("莲华吊销服", "local_only")).toMatchObject({ kind: "blocked", signed: { block: { kind: "signer_revoked" } } });
  });

  it("改选可选组后：自动模式直接更新，先问模式给出增减的组名，改回原样即放行；仅本地检查不判", async () => {
    const id = "莲华可选组服";
    setMockSignedStatus(id, makeMockSignedStatus({ mode: "auto", selected_groups: ["shaders"] }));
    expect((await setSignedGroups(id, ["voice"])).state).toBe("groups_pending");
    expect(await packGateCheck(id, "full")).toMatchObject({ kind: "update", version_id: "signed-1-12" });
    expect(await packGateCheck(id, "local_only")).toMatchObject({ kind: "proceed" });

    await setSignedMode(id, "ask");
    expect(await packGateCheck(id, "full")).toMatchObject({
      kind: "confirm",
      signed: { confirm: [{ kind: "groups_changed", added: ["语音聊天"], removed: ["光影支持"] }] },
    });

    expect((await setSignedGroups(id, ["shaders"])).state).toBe("ok");
    expect(await packGateCheck(id, "full")).toMatchObject({ kind: "proceed" });
  });

  it("resolve_pack_link 认 Modrinth 与 CurseForge 整合包链接，拒绝其他链接", async () => {
    const mr = await resolvePackLink(`https://modrinth.com/modpack/fabulously-optimized/version/fo-641#petalfall-pack=${HASH_PREFIX}`);
    expect(mr).toMatchObject({
      platform: "modrinth",
      project_id: "1KVo5zza",
      version_id: "fo-641",
      resolved_from_slug: true,
      pack_hash_prefix: HASH_PREFIX,
      pack_hash_matches: true,
    });

    const cf = await resolvePackLink("https://www.curseforge.com/minecraft/modpacks/fabulously-optimized/files/5880001");
    expect(cf).toMatchObject({
      platform: "curseforge",
      resolved_from_slug: true,
      version_id: "5880001",
      pack_hash_matches: null,
    });

    const badHost = await resolvePackLink("https://example.com/modpack/foo").catch((e: unknown) => e);
    expect(badHost).toBeInstanceOf(IpcError);
    expect(badHost).toMatchObject({ code: PACK_LINK_INVALID, detail: { reason: "unknown_host" } });

    // 缺了 #petalfall-key= 的局域网 http 订阅链接按未知主机报，平台链接用 http 才报 not_https
    const lanHttp = await resolvePackLink("http://192.168.1.5:8080/packs/manifest.json").catch((e: unknown) => e);
    expect(lanHttp).toMatchObject({ code: PACK_LINK_INVALID, detail: { reason: "unknown_host" } });
    const platformHttp = await resolvePackLink("http://modrinth.com/modpack/foo").catch((e: unknown) => e);
    expect(platformHttp).toMatchObject({ code: PACK_LINK_INVALID, detail: { reason: "not_https" } });

    const notPack = await resolvePackLink("https://modrinth.com/mod/sodium").catch((e: unknown) => e);
    expect(notPack).toMatchObject({ code: PACK_LINK_INVALID, detail: { reason: "not_modpack" } });

    const signed = await resolvePackLink("https://modrinth.com/modpack/foo#petalfall-key=abc").catch((e: unknown) => e);
    expect(signed).toMatchObject({ code: PACK_LINK_INVALID, detail: { reason: "signed_subscription" } });
  });

  it("其余命令在假后端下返回合法结构，install_modpack 接受可选 expectedPackHash", async () => {
    expect(await revocationStatus()).toMatchObject({ serial: 1 });
    setMockRevocationStatus({ serial: 2, issued_at: "2026-12-02T00:00:00Z", fetched_at_ms: 1_764_633_600_000 });
    expect(await revocationStatus()).toEqual({ serial: 2, issued_at: "2026-12-02T00:00:00Z", fetched_at_ms: 1_764_633_600_000 });

    expect(await detachModpack("pack-a")).toEqual({ disabled: 0, moved_to: "" });
    expect(await packGateAcknowledgeTakedown("pack-a")).toBeGreaterThan(Date.now());
    await expect(packGatePrefetch(null)).resolves.toBeNull();
    await expect(packGateForgetUnreachable()).resolves.toBeNull();
    expect(await packVersionLink("pack-a")).toMatchObject({ hashed: false });
    expect(await autoFollowPreview("pack-a")).toMatchObject({ digest: "mock-auto-follow-digest", ask_first: [] });
    await expect(enableAutoFollow("pack-a", "mock-auto-follow-digest", true)).resolves.toBeNull();
    await expect(setAutoFollowDelay("pack-a", false)).resolves.toBeNull();

    const source: ModpackSource = { kind: "platform", platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-641" };
    const installed = await installModpack("t-hash", mockGameDir(), source, "带校验导入", [], HASH_PREFIX);
    expect(installed.version_id).toBe("带校验导入");
  });
});
