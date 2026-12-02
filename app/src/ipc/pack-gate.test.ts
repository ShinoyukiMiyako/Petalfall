import { invoke as tauriInvoke } from "@tauri-apps/api/core";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { IpcError } from "./errors";
import { resetMocks } from "./mock";
import { mockGameDir } from "./mock/handlers/config";
import { setMockGateVerdict, setMockRevocationStatus } from "./mock/handlers/pack-gate";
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
