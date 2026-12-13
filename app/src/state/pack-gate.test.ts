// @vitest-environment jsdom
import { act, createElement } from "react";
import { afterEach, describe, expect, it } from "vitest";
import type { PlanSummaryDto } from "../ipc/modpack-sync";
import { render, type Rendered } from "../test/dom";
import {
  allowedPackGateChoices,
  answerPackGate,
  askPackGate,
  clearAutoFollowRequest,
  getPackGatePrompt,
  requestAutoFollow,
  resetPackGate,
  useAutoFollowRequest,
  usePackGatePrompt,
  type PackGatePrompt,
} from "./pack-gate";

const EMPTY_SUMMARY: PlanSummaryDto = {
  counts: { add: 0, update: 1, remove: 0, unlink: 0, adopt: 0, keep: 0, unchanged: 10 },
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

const CONFIRM_PROMPT: PackGatePrompt = {
  instanceId: "pack-a",
  purpose: "launch",
  verdict: {
    kind: "confirm",
    version_id: "v2",
    version_label: "2.0.0",
    plan_digest: "digest-2",
    reasons: [{ key: "new_uploader:u-2", kind: "new_uploader", uploader_id: "u-2" }],
    summary: EMPTY_SUMMARY,
  },
};

const TAKEDOWN_PROMPT: PackGatePrompt = {
  instanceId: "pack-b",
  purpose: "launch",
  verdict: {
    kind: "takedown",
    version_label: "1.0.0",
    launched_with_it: true,
    can_roll_back: true,
    latest: { version_id: "v3", version_label: "3.0.0", older: false },
  },
};

let view: Rendered | undefined;

afterEach(() => {
  view?.unmount();
  view = undefined;
  resetPackGate();
});

describe("门禁卡容器", () => {
  it("挂出卡片并等待回答，回答后清空并结算 Promise", async () => {
    const seen: (PackGatePrompt | null)[] = [];
    function Probe() {
      seen.push(usePackGatePrompt());
      return null;
    }

    view = render(createElement(Probe));
    expect(seen.at(-1)).toBeNull();

    let pending!: Promise<string>;
    act(() => {
      pending = askPackGate(CONFIRM_PROMPT);
    });
    expect(seen.at(-1)).toEqual(CONFIRM_PROMPT);
    expect(getPackGatePrompt()).toEqual(CONFIRM_PROMPT);

    act(() => {
      answerPackGate("update_and_launch");
    });
    expect(await pending).toBe("update_and_launch");
    expect(seen.at(-1)).toBeNull();
    expect(getPackGatePrompt()).toBeNull();

    // 没有挂起卡片时再次作答为空操作
    expect(() => answerPackGate("cancel")).not.toThrow();
  });

  it("同时只挂一张卡：新的到来时旧的按 cancel 结算", async () => {
    const first = askPackGate(CONFIRM_PROMPT);
    expect(getPackGatePrompt()).toEqual(CONFIRM_PROMPT);

    const second = askPackGate(TAKEDOWN_PROMPT);
    expect(await first).toBe("cancel");
    expect(getPackGatePrompt()).toEqual(TAKEDOWN_PROMPT);

    answerPackGate("use_latest");
    expect(await second).toBe("use_latest");
    expect(getPackGatePrompt()).toBeNull();
  });

  it("各卡允许的选择按规则约束：吊销卡不许仍然启动，工程吊销不许回到上一版", async () => {
    expect(allowedPackGateChoices(CONFIRM_PROMPT.verdict, "launch")).toEqual(["update_and_launch", "launch_current", "cancel"]);
    expect(allowedPackGateChoices(TAKEDOWN_PROMPT.verdict, "launch")).toEqual(["roll_back", "use_latest", "launch_anyway", "cancel"]);
    expect(
      allowedPackGateChoices(
        {
          kind: "takedown",
          version_label: "1.0.0",
          launched_with_it: false,
          can_roll_back: false,
          latest: null,
        },
        "launch",
      ),
    ).toEqual(["launch_anyway", "cancel"]);

    expect(
      allowedPackGateChoices(
        {
          kind: "blocked",
          cause: { kind: "revoked_version" },
          can_roll_back: true,
        },
        "launch",
      ),
    ).toEqual(["roll_back", "detach", "cancel"]);

    const projectRevoked: PackGatePrompt = {
      instanceId: "pack-c",
      purpose: "launch",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_project" },
        can_roll_back: true,
      },
    };
    expect(allowedPackGateChoices(projectRevoked.verdict, "launch")).toEqual(["detach", "cancel"]);

    const pending = askPackGate(projectRevoked);
    expect(() => answerPackGate("launch_anyway")).toThrow(/不允许选择/);
    expect(() => answerPackGate("roll_back")).toThrow(/不允许选择/);
    expect(getPackGatePrompt()).toEqual(projectRevoked);

    answerPackGate("detach");
    expect(await pending).toBe("detach");
  });

  it("签名密钥被吊销（signer_revoked）：即使落入 blocked(can_roll_back=true) 或 confirm，状态层也只允许 detach 与 cancel", async () => {
    const blockedSigned: PackGatePrompt = {
      instanceId: "signed-revoked-b",
      purpose: "launch",
      verdict: {
        kind: "blocked",
        cause: { kind: "revoked_version" },
        can_roll_back: true,
        signed: { confirm: [], block: { kind: "signer_revoked" }, notices: [], update_notes: null },
      },
    };
    expect(allowedPackGateChoices(blockedSigned.verdict, "launch")).toEqual(["detach", "cancel"]);
    const p1 = askPackGate(blockedSigned);
    expect(() => answerPackGate("roll_back")).toThrow(/不允许选择/);
    expect(() => answerPackGate("launch_anyway")).toThrow(/不允许选择/);
    answerPackGate("detach");
    expect(await p1).toBe("detach");

    const confirmSigned: PackGatePrompt = {
      instanceId: "signed-revoked-c",
      purpose: "launch",
      verdict: {
        kind: "confirm",
        version_id: "v2",
        version_label: "2.0.0",
        plan_digest: "d-2",
        reasons: [],
        summary: EMPTY_SUMMARY,
        signed: { confirm: [], block: { kind: "signer_revoked" }, notices: [], update_notes: null },
      },
    };
    expect(allowedPackGateChoices(confirmSigned.verdict, "launch")).toEqual(["detach", "cancel"]);
    const p2 = askPackGate(confirmSigned);
    expect(() => answerPackGate("launch_current")).toThrow(/不允许选择/);
    expect(() => answerPackGate("update_and_launch")).toThrow(/不允许选择/);
    answerPackGate("cancel");
    expect(await p2).toBe("cancel");
  });

  it("下载设置未开启（restricted_files_disabled）：只允许开启并更新、按上次的内容启动与取消，不许直接更新", async () => {
    const restricted: PackGatePrompt = {
      instanceId: "signed-restricted",
      purpose: "launch",
      verdict: {
        kind: "confirm",
        version_id: "signed-1-13",
        version_label: "1.5.0",
        plan_digest: "",
        reasons: [],
        summary: EMPTY_SUMMARY,
        signed: { confirm: [], block: { kind: "restricted_files_disabled", count: 3 }, notices: [], update_notes: null },
      },
    };
    expect(allowedPackGateChoices(restricted.verdict, "launch")).toEqual(["enable_restricted", "launch_current", "cancel"]);
    // 其余确认卡不给这个选择
    expect(allowedPackGateChoices(CONFIRM_PROMPT.verdict, "launch")).not.toContain("enable_restricted");

    const pending = askPackGate(restricted);
    expect(() => answerPackGate("update_and_launch")).toThrow(/不允许选择/);
    answerPackGate("enable_restricted");
    expect(await pending).toBe("enable_restricted");
  });

  it("整合包卡上「立即更新」挂出的卡不给任何启动类的选择：确认只剩更新与取消，离线时只剩取消", async () => {
    expect(allowedPackGateChoices(CONFIRM_PROMPT.verdict, "update")).toEqual(["update_and_launch", "cancel"]);
    expect(allowedPackGateChoices(TAKEDOWN_PROMPT.verdict, "update")).toEqual(["roll_back", "use_latest", "cancel"]);

    const signedConfirm = (signed: NonNullable<Extract<PackGatePrompt["verdict"], { kind: "confirm" }>["signed"]>): PackGatePrompt["verdict"] => ({
      kind: "confirm",
      version_id: "signed-1-13",
      version_label: "1.5.0",
      plan_digest: "",
      reasons: [],
      summary: EMPTY_SUMMARY,
      signed,
    });
    expect(allowedPackGateChoices(signedConfirm({ confirm: [], block: { kind: "restricted_files_disabled", count: 3 }, notices: [], update_notes: null }), "update")).toEqual([
      "enable_restricted",
      "cancel",
    ]);
    expect(allowedPackGateChoices(signedConfirm({ confirm: [], block: { kind: "signature_invalid" }, notices: [], update_notes: null }), "update")).toEqual(["cancel"]);
    expect(
      allowedPackGateChoices(signedConfirm({ confirm: [], block: null, notices: [{ kind: "unreachable", serial: 12, ask: true }], update_notes: null }), "update"),
    ).toEqual(["cancel"]);

    const pending = askPackGate({ ...CONFIRM_PROMPT, purpose: "update" });
    expect(() => answerPackGate("launch_current")).toThrow(/不允许选择/);
    answerPackGate("update_and_launch");
    expect(await pending).toBe("update_and_launch");
  });
});

describe("自动跟随确认页请求", () => {
  it("按实例独立记录，清掉后恢复为 false", () => {
    let a = false;
    let b = false;
    function Probe() {
      a = useAutoFollowRequest("pack-a");
      b = useAutoFollowRequest("pack-b");
      return null;
    }

    view = render(createElement(Probe));
    expect([a, b]).toEqual([false, false]);

    act(() => {
      requestAutoFollow("pack-a");
    });
    expect([a, b]).toEqual([true, false]);

    act(() => {
      clearAutoFollowRequest("pack-a");
    });
    expect([a, b]).toEqual([false, false]);

    // 重复清理不出错
    expect(() => clearAutoFollowRequest("pack-a")).not.toThrow();
  });

  it("resetPackGate 取消挂起卡片并清空全部自动跟随请求", async () => {
    const pending = askPackGate(CONFIRM_PROMPT);
    requestAutoFollow("pack-a");
    resetPackGate();
    expect(await pending).toBe("cancel");
    expect(getPackGatePrompt()).toBeNull();
  });
});
