// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AUTO_FOLLOW_COPY, PACK_GATE_COPY } from "../copy/pack-follow";
import { IpcError } from "../ipc/errors";
import type { InstanceDto } from "../ipc/instances";
import { GAME_EXIT_EVENT } from "../ipc/launch";
import { DISTRIBUTION_BLOCKED, type BlockedFileDto, type ModpackInstallOutcomeDto } from "../ipc/modpack";
import type { ModpackSyncOutcomeDto, PlanSummaryDto } from "../ipc/modpack-sync";
import type { PackGateVerdictDto } from "../ipc/pack-gate";
import type { SignedCheckDto } from "../ipc/pack-signed";
import type { IpcRecorder } from "../test/fake-bridge";
import { accountDto, bootOverrides, callsOf, configDto, deferred, emit, instanceDto, resetRecorder, settle, startedStore } from "../test/launcher";
import { modpackSyncStatusDto } from "../test/modpack-update";
import { NetworkMonitor } from "./online";
import { answerPackGate, clearAutoFollowRequest, getPackGatePrompt, resetPackGate } from "./pack-gate";
import { modpackSyncStatusKey } from "./queries/modpack-follow";
import { clearModpackVersionRequest, getModpackVersionRequest, resetPackLinkRequests } from "./queries/pack-link";
import { signedStatusKey } from "./queries/pack-signed-card";
import { resources } from "./resource";
import { LauncherStore } from "./store";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../ipc/bridge", async (orig) => (await import("../test/fake-bridge")).fakeBridge(await orig(), ipc));

const T0 = 1_764_000_000_000;
const PACK_ID = "优化整合包";
const CF_PACK_ID = "探险整合包";
const LOCAL_PACK_ID = "本地整合包";
const PLAIN_ID = "原版生存";

const EMPTY_SUMMARY: PlanSummaryDto = {
  counts: { add: 0, update: 1, remove: 0, unlink: 0, adopt: 0, keep: 0, unchanged: 12 },
  added: [],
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
};

const BLOCKED_FILES: BlockedFileDto[] = [
  {
    project_id: 900001,
    file_id: 5000001,
    file_name: "blocked-a.jar",
    web_url: "https://www.curseforge.com/minecraft/mc-mods/blocked-a/files/5000001",
    destination: "mods/blocked-a.jar",
    sha1: "3f786850e387550fdab836ed7e6dc881de23001b",
    fingerprint: 0,
    size: 1024,
  },
];

function platformInstance(id: string, platform: "modrinth" | "curseforge", projectId: string, versionId: string): InstanceDto {
  return instanceDto(id, {
    isolated: true,
    modpack: { platform, project_id: projectId, version_id: versionId, name: id, version: "1.0.0" },
  });
}

function localPackInstance(id: string): InstanceDto {
  return instanceDto(id, {
    isolated: true,
    modpack: { platform: null, project_id: null, version_id: null, name: id, version: "1.0.0" },
  });
}

function syncOutcome(id: string, versionNumber: string): ModpackSyncOutcomeDto {
  return {
    instance_id: id,
    version: { version_id: `v-${versionNumber}`, version_number: versionNumber, name: versionNumber, published_at: "2026-12-01T00:00:00Z" },
    history_id: "h-1",
    loader_changed: false,
    backup_ids: ["bk-1"],
    unlinked: [],
  };
}

/** 模拟游戏正常退出并收起会话，好让同一实例能再次发起启动测试。 */
async function finishRunning(instanceId: string): Promise<void> {
  const session = store.getState().sessions.find((s) => s.instanceId === instanceId);
  if (session === undefined) return;
  emit(GAME_EXIT_EVENT, {
    session_id: session.taskId,
    version_id: instanceId,
    exit_code: 0,
    crashed: false,
    killed: false,
    duration_ms: 1000,
  });
  await settle();
  store.actions.dismissSession(session.taskId);
}

let store: LauncherStore;
let instances: InstanceDto[];

beforeEach(async () => {
  vi.useFakeTimers();
  vi.setSystemTime(T0);
  resetRecorder(ipc);
  resetPackGate();
  resetPackLinkRequests();
  instances = [
    platformInstance(PACK_ID, "modrinth", "1KVo5zza", "fo-641"),
    platformInstance(CF_PACK_ID, "curseforge", "396246", "5880001"),
    localPackInstance(LOCAL_PACK_ID),
    instanceDto(PLAIN_ID, { isolated: true }),
  ];
  bootOverrides(ipc);
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("launch_game", () => ({ pid: 42, offline: false }));
  store = await startedStore();
});

afterEach(() => {
  store.stop();
  resetPackGate();
  resetPackLinkRequests();
  vi.useRealTimers();
});

describe("启动前检查的触发、重入、取消与跳过", () => {
  it("普通实例与本地导入整合包不走 pack_gate_check，直接启动", async () => {
    await store.actions.launch(PLAIN_ID);
    await store.actions.launch(LOCAL_PACK_ID);
    expect(callsOf(ipc, "pack_gate_check")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(2);
  });

  it("重入保护与取消：检查期间再次点启动不重复请求，取消后晚到结果被丢弃且不启动", async () => {
    const gate = deferred<PackGateVerdictDto>();
    ipc.overrides.set("pack_gate_check", () => gate.promise);

    const first = store.actions.launch(PACK_ID);
    await settle();
    expect(store.getState().packChecks[PACK_ID]).toBeDefined();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: PACK_ID, mode: "full" }]);

    // 同一实例重入直接返回
    await store.actions.launch(PACK_ID);
    expect(callsOf(ipc, "pack_gate_check")).toHaveLength(1);

    // 取消后清除检查态，晚到的结果丢弃
    store.actions.cancelPackCheck(PACK_ID);
    expect(store.getState().packChecks[PACK_ID]).toBeUndefined();
    gate.resolve({ kind: "proceed", notice: null });
    await first;
    await settle();
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("跳过检查：立即以 local_only 重查并带着直达目标启动，旧的 full 结果丢弃", async () => {
    const fullGate = deferred<PackGateVerdictDto>();
    ipc.overrides.set("pack_gate_check", (args) => {
      if (args.mode === "full") return fullGate.promise;
      return { kind: "proceed", notice: null };
    });

    const qp = { kind: "singleplayer" as const, world_dir_name: "Survival" };
    const first = store.actions.quickPlay(PACK_ID, qp);
    await settle();
    expect(store.getState().packChecks[PACK_ID]?.quickPlay).toEqual(qp);

    await store.actions.skipPackCheck(PACK_ID);
    await settle();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([
      { id: PACK_ID, mode: "full" },
      { id: PACK_ID, mode: "local_only" },
    ]);
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: PACK_ID, quickPlay: qp })]);

    // 旧的 full 晚到时返回 blocked 也不再弹窗
    fullGate.resolve({ kind: "blocked", cause: { kind: "revoked_project" }, can_roll_back: false });
    await first;
    await settle();
    expect(getPackGatePrompt()).toBeNull();
  });
});

describe("放行通知、去重与入口提示", () => {
  it("unreachable 按平台一次运行只通知一次；takedown_acknowledged 写入入口提示并在恢复正常后清除", async () => {
    ipc.overrides.set("pack_gate_check", (args) => ({
      kind: "proceed",
      notice: { kind: "unreachable", platform: args.id === CF_PACK_ID ? "curseforge" : "modrinth", reason: "network", version_label: "1.0.0" },
    }));

    await store.actions.launch(PACK_ID);
    await settle();
    const modrinthWarnings = () => store.getState().toasts.filter((t) => t.title === PACK_GATE_COPY.notice.unreachableTitle("modrinth"));
    expect(modrinthWarnings()).toHaveLength(1);

    // 同一平台再次放行不再重复发通知
    await finishRunning(PACK_ID);
    await store.actions.launch(PACK_ID);
    await settle();
    expect(modrinthWarnings()).toHaveLength(1);

    // 另一平台照常通知一次
    await store.actions.launch(CF_PACK_ID);
    await settle();
    expect(store.getState().toasts.filter((t) => t.title === PACK_GATE_COPY.notice.unreachableTitle("curseforge"))).toHaveLength(1);

    // takedown_acknowledged 写入入口提示
    const untilMs = T0 + 7 * 24 * 60 * 60 * 1000;
    ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: { kind: "takedown_acknowledged", until_ms: untilMs } }));
    await finishRunning(PACK_ID);
    await store.actions.launch(PACK_ID);
    await settle();
    expect(store.getState().packEntryHints[PACK_ID]).toContain("当前版本已从平台撤下");

    // 无提示放行时清掉入口提示
    ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: null }));
    await finishRunning(PACK_ID);
    await store.actions.launch(PACK_ID);
    await settle();
    expect(store.getState().packEntryHints[PACK_ID]).toBeUndefined();
  });

  it("ownership_changed 失效整合包状态并发警告通知", async () => {
    let fetches = 0;
    const stop = resources.subscribe(
      modpackSyncStatusKey(PACK_ID),
      async () => {
        fetches += 1;
        return null;
      },
      () => undefined,
    );
    await settle();
    const before = fetches;

    ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: { kind: "ownership_changed" } }));
    await store.actions.launch(PACK_ID);
    await settle();
    stop();
    expect(fetches).toBeGreaterThan(before);
    expect(store.getState().toasts.some((t) => t.title === PACK_GATE_COPY.notice.ownershipChangedTitle)).toBe(true);
  });
});

describe("更新、确认、下架、吊销与失败通知动作", () => {
  it("update 结论排更新任务并带直达目标，更新完成后以 local_only 再过拦截并启动", async () => {
    const updateDone = deferred<ModpackSyncOutcomeDto>();
    ipc.overrides.set("pack_gate_check", (args) =>
      args.mode === "full"
        ? { kind: "update", version_id: "fo-650", version_label: "6.5.0", plan_digest: "dig-650" }
        : { kind: "proceed", notice: null },
    );
    ipc.overrides.set("update_modpack", () => updateDone.promise);

    const qp = { kind: "multiplayer" as const, address: "mc.example.com" };
    await store.actions.quickPlay(PACK_ID, qp);
    await settle();
    expect(callsOf(ipc, "update_modpack")).toEqual([
      expect.objectContaining({ id: PACK_ID, versionId: "fo-650", planDigest: "dig-650", confirmed: [] }),
    ]);
    expect(callsOf(ipc, "launch_game")).toEqual([]);

    updateDone.resolve(syncOutcome(PACK_ID, "6.5.0"));
    await settle();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([
      { id: PACK_ID, mode: "full" },
      { id: PACK_ID, mode: "local_only" },
    ]);
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: PACK_ID, quickPlay: qp })]);
  });

  it("启动前更新失败发带「按当前版本启动」的通知；distribution_blocked 失败发带查看详情动作的通知", async () => {
    ipc.overrides.set("pack_gate_check", (args) =>
      args.mode === "full"
        ? { kind: "update", version_id: "fo-650", version_label: "6.5.0", plan_digest: "dig-650" }
        : { kind: "proceed", notice: null },
    );
    ipc.overrides.set("update_modpack", () => Promise.reject(new IpcError("network_failed", "连接超时")));

    const qp = { kind: "singleplayer" as const, world_dir_name: "W1" };
    await store.actions.quickPlay(PACK_ID, qp);
    await settle();
    const failToast = store.getState().toasts.find((t) => t.title === PACK_GATE_COPY.updateFailed.title(PACK_ID));
    expect(failToast?.action?.label).toBe(PACK_GATE_COPY.updateFailed.launchCurrent);
    if (failToast?.action === undefined || !("run" in failToast.action)) throw new Error("应为可执行动作");
    await failToast.action.run();
    await settle();
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: PACK_ID, quickPlay: qp })]);

    // 手动更新以 distribution_blocked 失败：通知动作与导入一致，跳失败任务查看手动下载清单
    ipc.overrides.set("update_modpack", () => Promise.reject(new IpcError(DISTRIBUTION_BLOCKED, "需要手动下载", { files: BLOCKED_FILES })));
    await store.actions.updateModpack({
      instanceId: CF_PACK_ID,
      packName: CF_PACK_ID,
      fromVersion: "1.0.0",
      target: { versionId: "5880002", versionNumber: "1.1.0" },
      planDigest: "dig-cf",
      confirmed: [],
      choices: { restore_missing: [], keep_missing: [], adopt_pack: [] },
    });
    await settle();
    const cfTask = store.getState().tasks.find((t) => t.instanceId === CF_PACK_ID);
    expect(cfTask?.error?.blocked_files).toEqual(BLOCKED_FILES);
    const blockedToast = store.getState().toasts.at(-1);
    expect(blockedToast?.action).toEqual({ label: "查看", to: { page: "tasks", filter: "failed" } });
  });

  it("confirm 结论支持更新并启动、按当前版本启动与取消", async () => {
    const confirmVerdict: PackGateVerdictDto = {
      kind: "confirm",
      version_id: "fo-650",
      version_label: "6.5.0",
      plan_digest: "dig-c",
      reasons: [{ key: "new_uploader:u-9", kind: "new_uploader", uploader_id: "u-9" }],
      summary: EMPTY_SUMMARY,
    };
    ipc.overrides.set("pack_gate_check", () => confirmVerdict);

    // 按当前版本启动
    const p1 = store.actions.launch(PACK_ID);
    await settle();
    expect(getPackGatePrompt()?.verdict).toEqual(confirmVerdict);
    answerPackGate("launch_current");
    await p1;
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);

    // 更新并启动：带上全部理由 key
    await finishRunning(PACK_ID);
    ipc.overrides.set("update_modpack", () => syncOutcome(PACK_ID, "6.5.0"));
    const p2 = store.actions.launch(PACK_ID);
    await settle();
    ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: null }));
    answerPackGate("update_and_launch");
    await p2;
    await settle();
    expect(callsOf(ipc, "update_modpack")).toEqual([
      expect.objectContaining({ id: PACK_ID, versionId: "fo-650", planDigest: "dig-c", confirmed: ["new_uploader:u-9"] }),
    ]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(2);
  });

  it("takedown 结论支持回到上一版与仍然启动；blocked 结论支持转为普通实例且不启动", async () => {
    const takedown: PackGateVerdictDto = {
      kind: "takedown",
      version_label: "1.0.0",
      launched_with_it: true,
      can_roll_back: true,
      latest: { version_id: "fo-650", version_label: "6.5.0", older: false },
    };
    ipc.overrides.set("pack_gate_check", () => takedown);
    ipc.overrides.set("pack_gate_acknowledge_takedown", () => T0 + 7 * 24 * 60 * 60 * 1000);

    // 仍然启动：先记录确认并写入口提示，再启动
    const p1 = store.actions.launch(PACK_ID);
    await settle();
    answerPackGate("launch_anyway");
    await p1;
    expect(callsOf(ipc, "pack_gate_acknowledge_takedown")).toEqual([{ id: PACK_ID }]);
    expect(store.getState().packEntryHints[PACK_ID]).toBeDefined();
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);

    // 回到上一版：取 rollback_target 排回滚任务，完成后以 local_only 接着启动
    await finishRunning(PACK_ID);
    ipc.overrides.set("modpack_sync_status", () =>
      modpackSyncStatusDto({
        rollback_target: {
          backup_id: "bk-prev",
          version: { version_id: "fo-640", version_number: "6.4.0", name: "6.4.0", published_at: "2026-08-01T00:00:00Z" },
        },
      }),
    );
    ipc.overrides.set("rollback_modpack", () => syncOutcome(PACK_ID, "6.4.0"));
    const p2 = store.actions.launch(PACK_ID);
    await settle();
    ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: null }));
    answerPackGate("roll_back");
    await p2;
    await settle();
    expect(callsOf(ipc, "rollback_modpack")).toEqual([expect.objectContaining({ id: PACK_ID, backupId: "bk-prev", allowUnlisted: true })]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(2);

    // 吊销拦截卡选择转为普通实例：发通知、不启动
    const blocked: PackGateVerdictDto = { kind: "blocked", cause: { kind: "revoked_project" }, can_roll_back: false };
    ipc.overrides.set("pack_gate_check", () => blocked);
    ipc.overrides.set("detach_modpack", () => ({ disabled: 5, moved_to: ".petalfall/detached/1" }));
    const p3 = store.actions.launch(CF_PACK_ID);
    await settle();
    answerPackGate("detach");
    await p3;
    await settle();
    expect(callsOf(ipc, "detach_modpack")).toEqual([{ id: CF_PACK_ID }]);
    expect(store.getState().toasts.at(-1)).toMatchObject({
      tone: "success",
      title: PACK_GATE_COPY.detached.title,
      body: PACK_GATE_COPY.detached.body(5),
    });
    expect(callsOf(ipc, "launch_game")).toHaveLength(2);
  });

  it("签名档实例（无 modpack.json，signedPack=true）走 pack_gate_check，换钥通知展示新指纹，签名吊销选停用调用 unsubscribe_signed(true)", async () => {
    const SIGNED_ID = "莲华签名服";
    instances.push(instanceDto(SIGNED_ID, { isolated: true, modpack: null, signed_pack: true }));
    await store.actions.refreshInstances();
    await settle();

    // 放行并附带换钥通知：启动游戏并在通知里写明新指纹
    ipc.overrides.set("pack_gate_check", () => ({
      kind: "proceed",
      notice: null,
      signed: {
        confirm: [],
        block: null,
        notices: [
          {
            kind: "signer_rotated",
            signer: { key: "RWQnew", key_id: "0011223344556677", fingerprint: "cafe babe 1234 5678" },
          },
        ],
      },
    }));
    await store.actions.launch(SIGNED_ID);
    await settle();
    expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: SIGNED_ID, mode: "full" }]);
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: SIGNED_ID })]);
    expect(store.getState().toasts.some((t) => t.body?.includes("cafe babe 1234 5678"))).toBe(true);

    // 签名密钥吊销：选 detach 调用 unsubscribe_signed(id, true)，不调 detach_modpack，不启动
    await finishRunning(SIGNED_ID);
    ipc.overrides.set("pack_gate_check", () => ({
      kind: "blocked",
      cause: { kind: "revoked_project" },
      can_roll_back: false,
      signed: { confirm: [], block: { kind: "signer_revoked" }, notices: [] },
    }));
    ipc.overrides.set("unsubscribe_signed", () => null);
    const blocked = store.actions.launch(SIGNED_ID);
    await settle();
    answerPackGate("detach");
    await blocked;
    await settle();
    expect(callsOf(ipc, "unsubscribe_signed")).toEqual([{ id: SIGNED_ID, disablePackMods: true }]);
    expect(callsOf(ipc, "detach_modpack")).toEqual([]);
    expect(callsOf(ipc, "launch_game")).toHaveLength(1);
  });

  describe("签名档下载设置未开启（restricted_files_disabled）", () => {
    const SIGNED_ID = "莲华受限服";
    const restrictedVerdict: PackGateVerdictDto = {
      kind: "confirm",
      version_id: "signed-1-13",
      version_label: "1.5.0",
      plan_digest: "",
      reasons: [],
      summary: EMPTY_SUMMARY,
      signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 3 }, notices: [], update_notes: null },
    };

    beforeEach(async () => {
      instances.push(instanceDto(SIGNED_ID, { isolated: true, modpack: null, signed_pack: true }));
      await store.actions.refreshInstances();
      await settle();
    });

    it("开启并更新：先写设置再重跑完整检查，新结论为 update 时排更新任务，更新后启动；占用全部释放", async () => {
      let restrictedOn = false;
      ipc.overrides.set("update_config", (args) => {
        if (args.downloadRestrictedCurseforgeFiles === true) restrictedOn = true;
        return null;
      });
      ipc.overrides.set("get_config", () => configDto({ download_restricted_curseforge_files: restrictedOn }));
      ipc.overrides.set("pack_gate_check", (args) => {
        if (args.mode === "local_only") return { kind: "proceed", notice: null };
        return restrictedOn
          ? { kind: "update", version_id: "signed-1-13", version_label: "1.5.0", plan_digest: "dig-s13", signed: { confirm: [], block: null, notices: [] } }
          : restrictedVerdict;
      });
      const updateDone = deferred<ModpackSyncOutcomeDto>();
      ipc.overrides.set("update_modpack", () => updateDone.promise);

      const launching = store.actions.launch(SIGNED_ID);
      await settle();
      expect(getPackGatePrompt()?.verdict).toEqual(restrictedVerdict);
      answerPackGate("enable_restricted");
      await launching;
      await settle();

      // 写设置排在重跑之前：两次检查之间夹着一次 update_config
      expect(ipc.calls.filter((c) => c.cmd === "pack_gate_check" || c.cmd === "update_config")).toEqual([
        { cmd: "pack_gate_check", args: { id: SIGNED_ID, mode: "full" } },
        { cmd: "update_config", args: { downloadRestrictedCurseforgeFiles: true } },
        { cmd: "pack_gate_check", args: { id: SIGNED_ID, mode: "full" } },
      ]);
      expect(store.getState().settings?.downloadRestrictedCurseforgeFiles).toBe(true);
      expect(callsOf(ipc, "update_modpack")).toEqual([
        expect.objectContaining({ id: SIGNED_ID, versionId: "signed-1-13", planDigest: "dig-s13", confirmed: [] }),
      ]);
      expect(getPackGatePrompt()).toBeNull();
      expect(store.getState().packChecks[SIGNED_ID]).toBeUndefined();
      expect(callsOf(ipc, "launch_game")).toEqual([]);

      updateDone.resolve(syncOutcome(SIGNED_ID, "1.5.0"));
      await settle();
      expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: SIGNED_ID })]);

      // 没有残留占用：同一实例可以再次发起启动前检查
      await finishRunning(SIGNED_ID);
      ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: null }));
      await store.actions.launch(SIGNED_ID);
      await settle();
      expect(callsOf(ipc, "pack_gate_check")).toHaveLength(4);
      expect(callsOf(ipc, "launch_game")).toHaveLength(2);
    });

    it("开启并更新后重跑直接放行：照常启动，不被自己的占用当成重入挡掉", async () => {
      let restrictedOn = false;
      ipc.overrides.set("update_config", () => {
        restrictedOn = true;
        return null;
      });
      ipc.overrides.set("pack_gate_check", () => (restrictedOn ? { kind: "proceed", notice: null } : restrictedVerdict));

      const launching = store.actions.launch(SIGNED_ID);
      await settle();
      answerPackGate("enable_restricted");
      await launching;
      await settle();

      expect(callsOf(ipc, "pack_gate_check")).toHaveLength(2);
      expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: SIGNED_ID })]);
    });

    it("按上次的内容启动：照常启动，不写设置", async () => {
      ipc.overrides.set("pack_gate_check", () => restrictedVerdict);

      const launching = store.actions.launch(SIGNED_ID);
      await settle();
      answerPackGate("launch_current");
      await launching;
      await settle();

      // 启动本身会写 selectedVersion，这里只看下载设置那一项
      expect(callsOf(ipc, "update_config").filter((args) => "downloadRestrictedCurseforgeFiles" in args)).toEqual([]);
      expect(callsOf(ipc, "pack_gate_check")).toHaveLength(1);
      expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: SIGNED_ID })]);
    });

    it("写设置失败：不重跑检查、不启动，错误抛给启动入口，且不留占用", async () => {
      ipc.overrides.set("pack_gate_check", () => restrictedVerdict);
      ipc.overrides.set("update_config", () => Promise.reject(new IpcError("io", "配置文件被占用")));

      const launching = store.actions.launch(SIGNED_ID);
      await settle();
      answerPackGate("enable_restricted");
      await expect(launching).rejects.toThrow("配置文件被占用");
      await settle();

      expect(callsOf(ipc, "update_config")).toEqual([{ downloadRestrictedCurseforgeFiles: true }]);
      expect(callsOf(ipc, "pack_gate_check")).toHaveLength(1);
      expect(callsOf(ipc, "launch_game")).toEqual([]);

      // 占用已释放：再点启动会重新检查并再次弹出拦截卡
      const again = store.actions.launch(SIGNED_ID);
      await settle();
      expect(callsOf(ipc, "pack_gate_check")).toHaveLength(2);
      expect(getPackGatePrompt()?.instanceId).toBe(SIGNED_ID);
      answerPackGate("cancel");
      await again;
    });
  });

  describe("签名档整合包卡上的「立即更新」", () => {
    const SIGNED_ID = "莲华立即服";
    const NO_SIGNED = { confirm: [], block: null, notices: [], update_notes: null };
    const askVerdict: PackGateVerdictDto = {
      kind: "confirm",
      version_id: "signed-1-13",
      version_label: "1.5.0",
      plan_digest: "dig-s13",
      reasons: [{ key: "large_download", kind: "large_download", bytes: 600 * 1024 * 1024 }],
      summary: EMPTY_SUMMARY,
      signed: { confirm: [{ kind: "ask_mode", serial: 13, version: "1.5.0" }], block: null, notices: [], update_notes: "修复进服崩溃" },
    };

    beforeEach(async () => {
      instances.push(instanceDto(SIGNED_ID, { isolated: true, modpack: null, signed_pack: true }));
      await store.actions.refreshInstances();
      await settle();
      ipc.overrides.set("update_modpack", () => syncOutcome(SIGNED_ID, "1.5.0"));
    });

    it("自动模式：重新做完整检查，排上更新任务，更新完不启动游戏，占用全部释放", async () => {
      ipc.overrides.set("pack_gate_check", () => ({ kind: "update", version_id: "signed-1-13", version_label: "1.5.0", plan_digest: "dig-s13", signed: NO_SIGNED }));

      expect(await store.actions.updateSignedPackNow(SIGNED_ID)).toBeNull();
      await settle();

      expect(callsOf(ipc, "pack_gate_check")).toEqual([{ id: SIGNED_ID, mode: "full" }]);
      expect(callsOf(ipc, "update_modpack")).toEqual([expect.objectContaining({ id: SIGNED_ID, versionId: "signed-1-13", planDigest: "dig-s13", confirmed: [] })]);
      expect(getPackGatePrompt()).toBeNull();
      expect(callsOf(ipc, "launch_game")).toEqual([]);
      expect(store.getState().packChecks[SIGNED_ID]).toBeUndefined();
    });

    it("要确认的：照卡上已有的结论挂出「立即更新」来源的确认卡，不再联网；点更新后带上确认过的理由排任务，不启动", async () => {
      const pending = store.actions.updateSignedPackNow(SIGNED_ID, askVerdict);
      await settle();
      expect(callsOf(ipc, "pack_gate_check")).toEqual([]);
      expect(getPackGatePrompt()).toEqual({ instanceId: SIGNED_ID, verdict: askVerdict, purpose: "update" });

      answerPackGate("update_and_launch");
      expect(await pending).toBeNull();
      await settle();
      expect(callsOf(ipc, "update_modpack")).toEqual([expect.objectContaining({ id: SIGNED_ID, versionId: "signed-1-13", planDigest: "dig-s13", confirmed: ["large_download"] })]);
      expect(callsOf(ipc, "launch_game")).toEqual([]);
    });

    it("卡上列出新增主机：点更新后任务带上主机确认，下载失败后重试仍带着", async () => {
      const signed: SignedCheckDto = {
        confirm: [{ kind: "new_hosts", hosts: [{ host: "cdn.lianhua.example", encrypted: true, lan: false, role: "files" }] }],
        block: null,
        notices: [],
        update_notes: null,
      };
      const verdict: PackGateVerdictDto = { ...askVerdict, signed };
      let fail = true;
      ipc.overrides.set("update_modpack", () => {
        if (fail) throw new IpcError("network_failed", "下载失败：连接超时", { network: "timeout" });
        return syncOutcome(SIGNED_ID, "1.5.0");
      });

      const pending = store.actions.updateSignedPackNow(SIGNED_ID, verdict);
      await settle();
      answerPackGate("update_and_launch");
      await pending;
      await settle();
      const task = store.getState().tasks.find((t) => t.instanceId === SIGNED_ID);
      if (task === undefined || task.status !== "failed") throw new Error("更新任务应已失败");
      fail = false;
      store.actions.retryTask(task.id);
      await settle();
      expect(callsOf(ipc, "update_modpack").map((c) => c.confirmed)).toEqual([
        ["large_download", "signed_new_hosts"],
        ["large_download", "signed_new_hosts"],
      ]);
    });

    it("在确认卡上取消：不排任务，结论交回卡上显示", async () => {
      const pending = store.actions.updateSignedPackNow(SIGNED_ID, askVerdict);
      await settle();
      answerPackGate("cancel");
      expect(await pending).toEqual(askVerdict);
      expect(callsOf(ipc, "update_modpack")).toEqual([]);
    });

    it("缺下载设置：确认卡上开启并更新，先写设置再重跑检查，新结论为 update 时排任务，不启动", async () => {
      let restrictedOn = false;
      ipc.overrides.set("update_config", (args) => {
        if (args.downloadRestrictedCurseforgeFiles === true) restrictedOn = true;
        return null;
      });
      ipc.overrides.set("get_config", () => configDto({ download_restricted_curseforge_files: restrictedOn }));
      ipc.overrides.set("pack_gate_check", () =>
        restrictedOn
          ? { kind: "update", version_id: "signed-1-13", version_label: "1.5.0", plan_digest: "dig-s13", signed: NO_SIGNED }
          : { ...askVerdict, plan_digest: "", reasons: [], signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 2 }, notices: [], update_notes: null } },
      );

      const pending = store.actions.updateSignedPackNow(SIGNED_ID);
      await settle();
      expect(getPackGatePrompt()?.purpose).toBe("update");
      answerPackGate("enable_restricted");
      expect(await pending).toBeNull();
      await settle();

      expect(ipc.calls.filter((c) => c.cmd === "pack_gate_check" || c.cmd === "update_config")).toEqual([
        { cmd: "pack_gate_check", args: { id: SIGNED_ID, mode: "full" } },
        { cmd: "update_config", args: { downloadRestrictedCurseforgeFiles: true } },
        { cmd: "pack_gate_check", args: { id: SIGNED_ID, mode: "full" } },
      ]);
      expect(callsOf(ipc, "update_modpack")).toHaveLength(1);
      expect(callsOf(ipc, "launch_game")).toEqual([]);
      expect(store.getState().packChecks[SIGNED_ID]).toBeUndefined();
    });

    it("没有可应用的新版本（签名无效、放行）：不挂卡，把结论交回卡上", async () => {
      const invalid: PackGateVerdictDto = { ...askVerdict, reasons: [], signed: { confirm: [], block: { kind: "signature_invalid" }, notices: [], update_notes: null } };
      ipc.overrides.set("pack_gate_check", () => invalid);
      expect(await store.actions.updateSignedPackNow(SIGNED_ID)).toEqual(invalid);
      expect(getPackGatePrompt()).toBeNull();

      const proceed: PackGateVerdictDto = { kind: "proceed", notice: null, signed: NO_SIGNED };
      ipc.overrides.set("pack_gate_check", () => proceed);
      expect(await store.actions.updateSignedPackNow(SIGNED_ID)).toEqual(proceed);
      expect(callsOf(ipc, "update_modpack")).toEqual([]);
      expect(callsOf(ipc, "launch_game")).toEqual([]);
    });
  });

  it("更新完成（modsChanged）与切换游戏目录均会失效 signed-pack-status 缓存", async () => {
    const SIGNED_ID = "莲华缓存服";
    instances.push(instanceDto(SIGNED_ID, { isolated: true, modpack: null, signed_pack: true }));
    await store.actions.refreshInstances();
    await settle();

    let signedFetches = 0;
    const stop = resources.subscribe(
      signedStatusKey(SIGNED_ID),
      async () => {
        signedFetches += 1;
        return null;
      },
      () => undefined,
    );
    await settle();
    expect(signedFetches).toBe(1);

    // 启动前检查直接放行、没有更新时也重取，卡上的检查时刻才跟得上
    ipc.overrides.set("pack_gate_check", () => ({ kind: "proceed", notice: null, signed: { confirm: [], block: null, notices: [] } }));
    await store.actions.launch(SIGNED_ID);
    await settle();
    expect(signedFetches).toBe(2);
    await finishRunning(SIGNED_ID);

    // 签名档自动更新落地后（modsChanged），signed-pack-status 缓存失效重取
    ipc.overrides.set("pack_gate_check", (args) =>
      args.mode === "full"
        ? { kind: "update", version_id: "signed-1-13", version_label: "1.5.0", plan_digest: "dig-s13" }
        : { kind: "proceed", notice: null },
    );
    ipc.overrides.set("update_modpack", () => syncOutcome(SIGNED_ID, "1.5.0"));
    await store.actions.launch(SIGNED_ID);
    await settle();
    expect(signedFetches).toBeGreaterThan(2);

    // 切换游戏目录时同样失效 signed-pack-status
    const beforeSwitch = signedFetches;
    ipc.overrides.set("set_game_directory", (args) => ({ game_dir: args.path }));
    await store.actions.setGameDirectory("D:/OtherGames/.minecraft");
    await settle();
    expect(signedFetches).toBeGreaterThan(beforeSwitch);
    stop();
  });
});

describe("预取、网络恢复与订阅导入跟进", () => {
  it("首次读到实例列表触发一次 pack_gate_prefetch(null)，网络由离线转在线触发 pack_gate_forget_unreachable", async () => {
    expect(callsOf(ipc, "pack_gate_prefetch")).toEqual([{ ids: null }]);

    // 单独用可注入网络监视器验证离线转在线
    const target = new EventTarget();
    let online = false;
    const monitor = new NetworkMonitor(async () => online, {
      navigatorOnline: () => online,
      target: () => target,
    });
    const store2 = new LauncherStore({ network: monitor });
    store2.start();
    await settle();

    online = true;
    target.dispatchEvent(new Event("online"));
    await settle();
    expect(callsOf(ipc, "pack_gate_forget_unreachable")).toHaveLength(1);
    store2.stop();
  });

  it("installModpack 透传 expectedPackHash，followAfter=auto 落地后请求自动跟随确认页并发带确认动作的通知", async () => {
    const hash = "0123456789abcdef0123456789abcdef";
    const outcome: ModpackInstallOutcomeDto = {
      version_id: "新订阅包",
      version_dir: "D:/Games/.minecraft/versions/新订阅包",
      modpack: {
        schema: 1,
        format: "modrinth",
        platform: "modrinth",
        project_id: "1KVo5zza",
        version_id: "fo-650",
        name: "Fabulously Optimized",
        version: "6.5.0",
        minecraft: "1.21.1",
        loader: { kind: "fabric", version: "0.16.9" },
        remote_files: 40,
        override_files: 10,
        installed_at: 1_764_000_000,
      },
    };
    ipc.overrides.set("install_modpack", () => outcome);
    ipc.overrides.set("get_instance_settings", () => ({
      description: null,
      cover: null,
      cover_image: null,
      background: "follow",
      background_image: null,
      isolation: "follow_global",
      memory_mb: null,
      java: "auto",
      jvm_args: "",
      resolution: { width: 854, height: 480 },
      fullscreen: false,
      window_follows_global: null,
    }));
    ipc.overrides.set("set_instance_settings", (args) => args.settings);
    ipc.overrides.set("set_sidebar_pins", (args) => args.pins);

    await store.actions.installModpack({
      source: { kind: "platform", platform: "modrinth", project_id: "1KVo5zza", version_id: "fo-650" },
      name: "新订阅包",
      cover: "meadow",
      packName: "Fabulously Optimized",
      packVersion: "6.5.0",
      modCount: 40,
      mcVersion: "1.21.1",
      loader: "fabric",
      loaderVersion: "0.16.9",
      excludedOptional: [],
      expectedPackHash: hash,
      followAfter: "auto",
    });
    await settle();

    expect(callsOf(ipc, "install_modpack")).toEqual([expect.objectContaining({ expectedPackHash: hash })]);
    const toast = store.getState().toasts.at(-1);
    expect(toast).toMatchObject({
      tone: "success",
      title: AUTO_FOLLOW_COPY.followAfterTitle("新订阅包"),
      body: AUTO_FOLLOW_COPY.followAfterBody,
      action: { label: AUTO_FOLLOW_COPY.followAfterAction, to: { page: "instance", id: "新订阅包", tab: "overview" } },
    });
    clearAutoFollowRequest("新订阅包");
  });
});

describe("门禁在途重命名/删除、弹窗期重入与二次校验、回滚失败文案", () => {
  it("pack_gate_check 在途重命名实例后：正常放行与抛错均按新名清理 packChecks 且放行按新名启动", async () => {
    const RENAMED = "优化整合包-改名";
    const gate = deferred<PackGateVerdictDto>();
    ipc.overrides.set("pack_gate_check", () => gate.promise);
    ipc.overrides.set("rename_instance", (args) => {
      const next = args.newName as string;
      instances = instances.map((i) => (i.id === args.id ? { ...i, id: next } : i));
      return { id: next };
    });

    const launching = store.actions.launch(PACK_ID);
    await settle();
    expect(store.getState().packChecks[PACK_ID]).toBeDefined();

    await store.actions.renameInstance(PACK_ID, RENAMED);
    await settle();
    expect(store.getState().packChecks[PACK_ID]).toBeUndefined();
    expect(store.getState().packChecks[RENAMED]).toBeDefined();

    gate.resolve({ kind: "proceed", notice: null });
    await launching;
    await settle();
    expect(store.getState().packChecks[RENAMED]).toBeUndefined();
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: RENAMED })]);

    // 抛错路径同样按新名清理，不永久卡死在 checking
    await finishRunning(RENAMED);
    const RENAMED_2 = "优化整合包-再改";
    const failingGate = deferred<PackGateVerdictDto>();
    ipc.overrides.set("pack_gate_check", () => failingGate.promise);

    const failing = store.actions.launch(RENAMED);
    await settle();
    await store.actions.renameInstance(RENAMED, RENAMED_2);
    await settle();
    expect(store.getState().packChecks[RENAMED_2]).toBeDefined();

    failingGate.reject(new IpcError("network_failed", "检查失败"));
    await expect(failing).rejects.toThrow("检查失败");
    expect(store.getState().packChecks[RENAMED_2]).toBeUndefined();
  });

  it("删除实例同步清理在途 packChecks 与挂起的门禁卡，晚到结果不再启动", async () => {
    const confirmVerdict: PackGateVerdictDto = {
      kind: "confirm",
      version_id: "fo-650",
      version_label: "6.5.0",
      plan_digest: "dig-del",
      reasons: [{ key: "u1", kind: "new_uploader", uploader_id: "u1" }],
      summary: EMPTY_SUMMARY,
    };
    ipc.overrides.set("pack_gate_check", () => confirmVerdict);
    ipc.overrides.set("delete_instance", (args) => {
      instances = instances.filter((i) => i.id !== args.id);
      return null;
    });

    const p = store.actions.launch(PACK_ID);
    await settle();
    expect(getPackGatePrompt()?.instanceId).toBe(PACK_ID);

    await store.actions.deleteInstance(PACK_ID, 0);
    await p;
    await settle();
    expect(getPackGatePrompt()).toBeNull();
    expect(store.getState().packChecks[PACK_ID]).toBeUndefined();
    expect(callsOf(ipc, "launch_game")).toEqual([]);
  });

  it("门禁弹窗挂起期间拦截同实例重入；弹窗等待期间切号或另一局进入加载，放行时重走二次校验", async () => {
    const confirmVerdict: PackGateVerdictDto = {
      kind: "confirm",
      version_id: "fo-650",
      version_label: "6.5.0",
      plan_digest: "dig-re",
      reasons: [{ key: "u1", kind: "new_uploader", uploader_id: "u1" }],
      summary: EMPTY_SUMMARY,
    };
    ipc.overrides.set("pack_gate_check", () => confirmVerdict);

    // 准备第二个账户以便弹窗期间切换
    const secondAccount = accountDto({ uuid: "00000000-0000-0000-0000-000000000002", name: "PlayerTwo" });
    ipc.overrides.set("list_accounts", () => [accountDto(), secondAccount]);
    ipc.overrides.set("current_account", () => secondAccount);
    ipc.overrides.set("set_current_account", () => null);

    const p1 = store.actions.launch(PACK_ID);
    await settle();
    expect(callsOf(ipc, "pack_gate_check")).toHaveLength(1);

    // 弹窗打开期间再次点击启动：被重入拦截，不发第二次 pack_gate_check
    await store.actions.launch(PACK_ID);
    expect(callsOf(ipc, "pack_gate_check")).toHaveLength(1);

    // 弹窗等待期间切换活动账户，选「按当前版本启动」时必须用新活动账户启动
    await store.actions.selectAccount(secondAccount.uuid);
    await settle();
    answerPackGate("launch_current");
    await p1;
    await settle();
    expect(callsOf(ipc, "launch_game")).toEqual([expect.objectContaining({ versionId: PACK_ID, accountUuid: secondAccount.uuid })]);

    // 弹窗等待期间另一局开始加载（违反准入规则）：选择「按当前版本启动」时必须被准入拦截，不直接 startLaunch
    await finishRunning(PACK_ID);
    const slowLaunch = deferred<{ pid: number; offline: boolean }>();
    ipc.overrides.set("launch_game", () => slowLaunch.promise);
    const p2 = store.actions.launch(PACK_ID);
    await settle();
    // 另一普通实例进入加载中
    const otherLaunch = store.actions.launch(PLAIN_ID);
    await settle();
    expect(callsOf(ipc, "launch_game")).toHaveLength(2);

    answerPackGate("launch_current");
    await expect(p2).rejects.toThrow();
    expect(callsOf(ipc, "launch_game")).toHaveLength(2);
    slowLaunch.resolve({ pid: 99, offline: false });
    await otherLaunch;
  });

  it("门禁触发的回滚任务失败后：发「整合包回滚失败」通知且不提供「按当前版本启动」", async () => {
    const blocked: PackGateVerdictDto = { kind: "blocked", cause: { kind: "revoked_version" }, can_roll_back: true };
    ipc.overrides.set("pack_gate_check", () => blocked);
    ipc.overrides.set("modpack_sync_status", () =>
      modpackSyncStatusDto({
        rollback_target: {
          backup_id: "bk-prev",
          version: { version_id: "fo-640", version_number: "6.4.0", name: "6.4.0", published_at: "2026-08-01T00:00:00Z" },
        },
      }),
    );
    ipc.overrides.set("rollback_modpack", () => Promise.reject(new IpcError("io", "备份文件损坏")));

    const p = store.actions.launch(PACK_ID);
    await settle();
    answerPackGate("roll_back");
    await p;
    await settle();

    const toast = store.getState().toasts.at(-1);
    expect(toast?.title).toBe(PACK_GATE_COPY.rollbackFailed.title(PACK_ID));
    expect(toast?.title).not.toContain("更新失败");
    expect(toast?.action).toEqual({ label: PACK_GATE_COPY.rollbackFailed.viewDetail, to: { page: "tasks", filter: "failed" } });
  });

  it("下架门禁卡选择 use_latest 时写入目标实例的版本预选请求", async () => {
    const takedown: PackGateVerdictDto = {
      kind: "takedown",
      version_label: "1.0.0",
      launched_with_it: false,
      can_roll_back: false,
      latest: { version_id: "fo-650", version_label: "6.5.0", older: false },
    };
    ipc.overrides.set("pack_gate_check", () => takedown);

    const p = store.actions.launch(PACK_ID);
    await settle();
    answerPackGate("use_latest");
    await p;
    await settle();

    expect(getModpackVersionRequest(PACK_ID)).toEqual({ versionId: "fo-650", versionLabel: "6.5.0", packHash: null });
    clearModpackVersionRequest(PACK_ID);
  });
});
