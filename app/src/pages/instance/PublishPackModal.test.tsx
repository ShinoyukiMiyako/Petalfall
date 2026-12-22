// @vitest-environment jsdom
import { MotionGlobalConfig } from "framer-motion";
import { act, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { IpcError } from "../../ipc/errors";
import type { InstanceDto } from "../../ipc/instances";
import { APP_NAME } from "../../lib/app-info";
import { resetMocks } from "../../ipc/mock";
import { mockGameDir } from "../../ipc/mock/handlers/config";
import { MOCK_STEP_MS } from "../../ipc/mock/handlers/instances";
import { seedMockPublisher } from "../../ipc/mock/handlers/pack-publish";
import {
  PACK_SIGNED_ERROR,
  createPublisherKey,
  getPublisherForInstance,
  importPublisherBackup,
  publishPack,
  rotatePublisherKey,
  type PublishFileDto,
  type PublishPreviewDto,
  type PublishPreviewWire,
  type PublisherDto,
} from "../../ipc/pack-signed";
import { OverlayRoot } from "../../shell/overlay";
import { pickSaveFile } from "../../shell/platform";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { previewPackPublish } from "../../state/queries/pack-publish";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, configDto, instanceDto, resetRecorder, settle } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import { PickFolderProvider } from "../discover/platform";
import InstancePage from "./index";
import { PUBLISH_COPY } from "./publish-copy";
import {
  buildPublishOptions,
  configureValidationError,
  effectiveSource,
  includedFilesOf,
  initialPublishDraft,
  publishSubmitReason,
  restrictedFileCount,
  suggestPackId,
  validateFilesBaseUrl,
  validateManifestUrl,
  validateOptionalUrl,
  validatePackId,
} from "./PublishPackModal";
import styles from "./PublishPackModal.module.css";
import { configureIssues, flaggedIssues } from "./publish-pack/draft";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));
vi.mock("../../shell/platform", async (orig) => {
  const actual = await orig<typeof import("../../shell/platform")>();
  return { ...actual, pickSaveFile: vi.fn(actual.pickSaveFile) };
});

const ID = "樱花生存";
const NOW = new Date(2026, 11, 2, 12, 0, 0).getTime();

let view: Rendered | undefined;
let nav: NavApi;
let instances: InstanceDto[];
let mockPickFolder: ReturnType<typeof vi.fn<(defaultPath: string, title: string) => Promise<string | null>>>;

function Probe() {
  nav = useNav();
  return null;
}

function Routed() {
  const { route } = useNav();
  return route.page === "instance" ? <InstancePage key={routeKey(route)} route={route} /> : null;
}

function Providers({ children }: { children: ReactNode }) {
  return (
    <AppearanceProvider initial={DEFAULT_APPEARANCE}>
      <LauncherProvider>
        <ShellProvider>
          <PickFolderProvider value={mockPickFolder}>
            <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
              {children}
              <OverlayRoot />
            </RemoteImageProvider>
          </PickFolderProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

function textOf(node: Node): string {
  return node.textContent ?? "";
}

function nameOf(el: Element): string {
  return el.getAttribute("aria-label") ?? textOf(el);
}

function dialog(): HTMLElement {
  const el = document.querySelector<HTMLElement>('[role="dialog"]');
  if (el === null) throw new Error("没有打开的对话框");
  return el;
}

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => nameOf(b) === name || textOf(b) === name);
  if (found === undefined) throw new Error(`找不到按钮：${name}`);
  return found;
}

function inputByLabel(labelText: string, root: ParentNode = dialog()): HTMLInputElement {
  const labels = [...root.querySelectorAll<HTMLLabelElement>("label")];
  const label = labels.find((l) => textOf(l).startsWith(labelText));
  if (label === undefined) throw new Error(`找不到标签：${labelText}`);
  const id = label.getAttribute("for");
  if (id === null) throw new Error(`标签 ${labelText} 缺少 for`);
  const el = root.querySelector<HTMLInputElement>(`#${CSS.escape(id)}`);
  if (el === null) throw new Error(`找不到关联输入框：${labelText}`);
  return el;
}

function setInputValue(input: HTMLInputElement, value: string): void {
  const setter = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set;
  act(() => {
    setter?.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
    input.dispatchEvent(new Event("change", { bubbles: true }));
  });
}

function clickEl(el: HTMLElement): void {
  act(() => {
    el.click();
  });
}

async function openPublishModal() {
  clickEl(button("更多操作"));
  const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "发布为服务器整合包…");
  if (item === undefined) throw new Error("头图更多菜单中没有「发布为服务器整合包」");
  clickEl(item);
  await flush();
}

async function openInstanceAndModal() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
  await flush();
  await openPublishModal();
}

beforeEach(() => {
  MotionGlobalConfig.skipAnimations = true;
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
  resetMocks();
  stubMatchMedia(false);
  stubResizeObserver();
  stubCanvas();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      observe() {}
      disconnect() {}
    },
  );
  mockPickFolder = vi.fn(async () => "D:\\PublishOut\\lotus-v1");
  vi.mocked(pickSaveFile).mockReset();
  vi.mocked(pickSaveFile).mockResolvedValue("D:\\Keys\\lotus-survival.petalfall-keys");

  instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }] })];
  bootOverrides(ipc, { instances, config: configDto({ game_dir: mockGameDir() }) });
  ipc.overrides.set("list_instances", () => instances);
  ipc.overrides.set("art_status", () => ({ source: null, panorama: false }));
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
  ipc.overrides.set("list_mods", () => []);
  ipc.overrides.set("check_updates", () => ({ checked: [], candidates: [] }));
  ipc.overrides.set("list_instance_content", () => ({ resource_packs: [], shader_packs: [], worlds: [] }));
  ipc.overrides.set("memory_advice", () => ({
    total_mb: 16384,
    available_mb: 8192,
    version_id: ID,
    need_mb: 4096,
    limit: { mb: 16384, reason: "physical" },
    recommended_mb: 4096,
    factors: [],
  }));
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("list_history", () => []);
  ipc.overrides.set("rollback_checks", () => []);
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  MotionGlobalConfig.skipAnimations = false;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("发布弹窗：纯函数校验与构建", () => {
  it("从实例名生成合法默认 pack_id，纯中文退回 server-pack", () => {
    expect(suggestPackId("Lotus Survival!")).toBe("lotus-survival");
    expect(suggestPackId("樱花生存")).toBe("server-pack");
    expect(validatePackId("lotus-survival")).toBeNull();
    expect(validatePackId("-bad")).not.toBeNull();
    expect(validatePackId("BadCase")).not.toBeNull();
  });

  it("校验清单地址、自托管基址与可选链接格式", () => {
    expect(validateManifestUrl("https://pack.example.org/manifest.json")).toBeNull();
    expect(validateManifestUrl("http://192.168.1.5:8080/pack/manifest.json")).toBeNull();
    expect(validateManifestUrl("https://pack.example.org/")).not.toBeNull();
    expect(validateManifestUrl("https://pack.example.org/manifest.json?v=2")).toBeNull();
    for (const url of ["https://pack.example.org/manifest.json#frag", "https://pack.example.org/manifest.json#"]) {
      expect(validateManifestUrl(url)).toBe("清单地址不能带有片段（# 及其后的内容）");
    }
    expect(validateManifestUrl("ftp://pack.example.org/manifest.json")).not.toBeNull();

    const manifest = "https://pack.example.org/manifest.json";
    expect(validateFilesBaseUrl("", manifest)).toBeNull();
    expect(validateFilesBaseUrl("https://pack.example.org/files/", manifest)).toBeNull();
    expect(validateFilesBaseUrl("https://pack.example.org/files", manifest)).not.toBeNull();
    for (const url of ["https://pack.example.org/files/?a=1", "https://pack.example.org/files/?", "https://pack.example.org/files/#"]) {
      expect(validateFilesBaseUrl(url, manifest)).toBe("自托管文件基址不能带有查询参数或片段（? 或 # 及其后的内容）");
    }
    expect(validateFilesBaseUrl("http://files.example.org/files/", manifest)).toBe(PUBLISH_COPY.validation.filesBaseNeedsHttps);
    expect(validateFilesBaseUrl("http://192.168.1.5:8080/files/", "http://192.168.1.5:8080/manifest.json")).toBeNull();

    expect(validateOptionalUrl("https://example.org", "homepage")).toBeNull();
    for (const url of ["https://new.example.org/manifest.json#x", "https://new.example.org/manifest.json#"]) {
      expect(validateOptionalUrl(url, "movedTo")).toBe("迁址地址不能带有片段（# 及其后的内容）");
    }
  });

  it("备份文件未导出前 publishSubmitReason 始终禁用主发布按钮", () => {
    const unexported: PublisherDto = {
      pack_id: "lotus",
      signer: { key: "RWtest", key_id: "1234", fingerprint: "aaaa bbbb cccc dddd" },
      backup_keys: [],
      epoch: 1,
      serial: 0,
      manifest_url: null,
      files_base: null,
      backup_exported: false,
    };
    const common = {
      destination: "D:\\Out",
      passphrase: "secret",
      gameDir: mockGameDir(),
      lockReason: undefined,
      blocked: null,
    };
    expect(publishSubmitReason({ ...common, publisher: null })).toBe("请先生成发布密钥并完成备份导出");
    expect(publishSubmitReason({ ...common, publisher: unexported })).toBe("请先生成发布密钥并完成备份导出");
    expect(publishSubmitReason({ ...common, publisher: { ...unexported, backup_exported: true } })).toBeUndefined();
  });

  it("buildPublishOptions 过滤未纳入项并遵守有效期默认关闭", async () => {
    const preview = await previewPackPublish(ID);
    const draft = initialPublishDraft(preview, ID);
    expect(draft.validDaysEnabled).toBe(false);
    expect(draft.include.has("servers.dat")).toBe(false);
    const nextDraft = {
      ...draft,
      packId: "lotus-survival",
      manifestUrl: "https://pack.example.org/manifest.json",
      groups: [{ id: "opt-ui", name: "界面包", summary: null, default: true }],
      fileGroups: { "resourcepacks/lotus-ui.zip": "opt-ui", "servers.dat": "opt-ui" },
    };
    expect(configureValidationError(nextDraft)).toBeNull();
    expect(configureValidationError({ ...nextDraft, validDaysEnabled: true, validDays: "3650" })).toBeNull();
    expect(configureValidationError({ ...nextDraft, validDaysEnabled: true, validDays: "3651" })).toBe("有效天数须为 1 至 3650 之间的整数");
    const built = buildPublishOptions(nextDraft, preview);
    expect(built.valid_days).toBeNull();
    expect(built.include).not.toContain("servers.dat");
    expect(built.file_groups).toEqual({ "resourcepacks/lotus-ui.zip": "opt-ui" });
    expect(includedFilesOf(preview.files, nextDraft.include).some((f) => f.path === "servers.dat")).toBe(false);
    expect(built.self_host_all).toBe(false);
  });

  it("configureIssues 按画面顺序列出全部问题；空着的字段改动过或离开过分页后才标红，填错的立即标红", async () => {
    const draft = { ...initialPublishDraft(await previewPackPublish(ID), ID), memoryMb: "abc", javaMajor: "7", movedTo: "new.example.org" };
    const issues = configureIssues(draft);
    expect(issues).toEqual([
      { field: "manifestUrl", tab: "basics", message: "请填写清单地址", missing: true },
      { field: "memoryMb", tab: "release", message: "推荐内存须为 1 至 262144 之间的整数", missing: false },
      { field: "javaMajor", tab: "release", message: "推荐 Java 主版本须为 8 至 64 之间的整数", missing: false },
      { field: "movedTo", tab: "release", message: "迁址地址须为不含用户信息与片段的 HTTP 或 HTTPS 地址", missing: false },
    ]);
    expect(configureValidationError(draft)).toBe("请填写清单地址");
    expect(flaggedIssues(issues, new Set()).map((issue) => issue.field)).toEqual(["memoryMb", "javaMajor", "movedTo"]);
    expect(flaggedIssues(issues, new Set(["manifestUrl"])).map((issue) => issue.field)).toEqual(["manifestUrl", "memoryMb", "javaMajor", "movedTo"]);
  });

  it("选了全部自己托管时平台文件按自托管计，受限文件不再提示", async () => {
    const preview = await previewPackPublish(ID);
    const draft = { ...initialPublishDraft(preview, ID), packId: "lotus-survival", manifestUrl: "https://pack.example.org/manifest.json" };
    const platformFile = preview.files.find((f) => f.source === "platform");
    expect(platformFile).toBeDefined();
    expect(restrictedFileCount(preview.files, draft.include, false)).toBeGreaterThan(0);

    const selfHosted = { ...draft, selfHostAll: true };
    expect(restrictedFileCount(preview.files, selfHosted.include, true)).toBe(0);
    expect(effectiveSource(platformFile!, true)).toBe("owner");
    expect(effectiveSource(platformFile!, false)).toBe("platform");
    expect(buildPublishOptions(selfHosted, preview).self_host_all).toBe(true);
  });
});

describe("发布假后端：6 条命令场景", () => {
  it("覆盖建钥、连续发布去重递增、读取发布者、换机导入与备用钥换钥", async () => {
    vi.useRealTimers();
    const preview = await previewPackPublish(ID);
    expect(preview.publisher).toBeNull();
    expect(preview.entries.find((e) => e.entry === "servers.dat")?.included).toBe(false);
    expect(preview.entries.find((e) => e.entry === "options.txt")?.allowed).toEqual(["soft", "seed"]);

    const options = buildPublishOptions(
      {
        ...initialPublishDraft(preview, ID),
        packId: "lotus-pack",
        manifestUrl: "https://pack.example.org/manifest.json",
        filesBase: "https://pack.example.org/files/",
      },
      preview,
    );

    await expect(
      publishPack({
        taskId: "t-no-key",
        gameDir: mockGameDir(),
        id: ID,
        options,
        passphrase: "pass",
        destination: "D:\\Out\\v1",
      }),
    ).rejects.toMatchObject({ code: PACK_SIGNED_ERROR.backupRequired });

    const created = await createPublisherKey(ID, options, "my-pass", "D:\\Keys\\lotus-pack.petalfall-keys");
    expect(created.backup_exported).toBe(true);
    expect(created.epoch).toBe(1);
    expect(created.serial).toBe(0);

    await expect(
      publishPack({
        taskId: "t-bad-pass",
        gameDir: mockGameDir(),
        id: ID,
        options,
        passphrase: "wrong",
        destination: "D:\\Out\\v1",
      }),
    ).rejects.toMatchObject({ code: PACK_SIGNED_ERROR.passphraseWrong });

    await expect(
      publishPack({
        taskId: "t-non-empty",
        gameDir: mockGameDir(),
        id: ID,
        options,
        passphrase: "my-pass",
        destination: "D:\\Out\\non-empty",
      }),
    ).rejects.toMatchObject({ code: PACK_SIGNED_ERROR.destinationNotEmpty });

    const first = await publishPack({
      taskId: "t-pub-1",
      gameDir: mockGameDir(),
      id: ID,
      options,
      passphrase: "my-pass",
      destination: "D:\\Out\\v1",
    });
    expect(first.epoch).toBe(1);
    expect(first.serial).toBe(1);
    expect(first.new_files).toBeGreaterThan(0);
    expect(first.link).toContain("#petalfall-key=");

    const second = await publishPack({
      taskId: "t-pub-2",
      gameDir: mockGameDir(),
      id: ID,
      options,
      passphrase: "my-pass",
      destination: "D:\\Out\\v2",
    });
    expect(second.serial).toBe(2);
    expect(second.new_files).toBe(0);

    const fetched = await getPublisherForInstance(ID);
    expect(fetched?.serial).toBe(2);

    const rotated = await rotatePublisherKey("lotus-pack", "D:\\Keys\\lotus-pack.petalfall-keys", "my-pass", "D:\\Keys\\lotus-pack-e2.petalfall-keys");
    expect(rotated.epoch).toBe(2);
    expect(rotated.serial).toBe(0);
    expect(rotated.signer.key).not.toBe(created.signer.key);

    const imported = await importPublisherBackup(
      ID,
      options,
      "D:\\Keys\\migrated-pack.petalfall-keys",
      "new-pass",
      "https://pack.example.org/manifest.json#petalfall-key=RWabc",
    );
    expect(imported.pack_id).toBe("migrated-pack");
    expect(imported.backup_exported).toBe(true);
    // 恢复成功即把实例改记到备份里的标识，配置沿用这次传入的
    expect((await getPublisherForInstance(ID))?.pack_id).toBe("migrated-pack");
    expect((await previewPackPublish(ID)).saved).toMatchObject({ pack_id: "migrated-pack", manifest_url: options.manifest_url });
  });

  it("作者不允许第三方分发的 CurseForge 文件在预览与发布统计里都算平台文件", async () => {
    vi.useRealTimers();
    seedMockPublisher(ID, "lotus-restricted", "my-pass");
    const preview = await previewPackPublish(ID);
    expect(preview.files.filter((f) => f.restricted)).toEqual([
      { path: "mods/sakura-decor-fabric-2.3.0.jar", size: 1024 * 1024, source: "platform", group: null, restricted: true },
    ]);
    const modFiles = preview.files.filter((f) => f.path.startsWith("mods/"));
    expect(preview.entries.find((e) => e.entry === "mods")).toMatchObject({
      files: modFiles.length,
      bytes: modFiles.reduce((sum, f) => sum + f.size, 0),
    });

    const draft = initialPublishDraft(preview, ID);
    expect(includedFilesOf(preview.files, draft.include).filter((f) => f.source === "platform").map((f) => f.path)).toEqual([
      "mods/sodium-fabric-0.6.0.jar",
      "mods/lithium-fabric-0.14.0.jar",
      "mods/sakura-decor-fabric-2.3.0.jar",
    ]);

    const outcome = await publishPack({
      taskId: "t-restricted",
      gameDir: mockGameDir(),
      id: ID,
      options: buildPublishOptions({ ...draft, manifestUrl: "https://pack.example.org/manifest.json" }, preview),
      passphrase: "my-pass",
      destination: "D:\\Out\\restricted",
    });
    expect(outcome.platform_files).toBe(3);
    expect(outcome.owner_files).toBe(7);
    expect(outcome.new_files).toBe(7);
  });
});

function restrictedPreview(files: PublishFileDto[]): PublishPreviewDto {
  return {
    instance_id: ID,
    minecraft: "1.21.1",
    loader: { kind: "fabric", version: "0.16.10" },
    entries: [
      { entry: "mods", policy: "managed", allowed: ["managed", "soft", "seed"], files: 4, bytes: 4 * 1024, included: true },
      { entry: "shaderpacks", policy: "soft", allowed: ["managed", "soft", "seed"], files: 1, bytes: 1024, included: false },
    ],
    files,
    saved: null,
    publisher: null,
    blocked: null,
  };
}

const RESTRICTED_NOTE_2 = `其中 2 个文件的作者不允许启动器直接下载。订阅者需要开启「自动下载受限的 CurseForge 文件」才能下载这些文件，未开启时${APP_NAME}将在订阅时询问。`;

describe("发布弹窗界面与交互", () => {
  it("首次发布：备份导出前主发布按钮不可用，口令输入隐藏回显，导出备份后解锁并完成发布", async () => {
    const clipboardWrite = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText: clipboardWrite } });

    await openInstanceAndModal();
    expect(textOf(dialog())).toContain("发布为服务器整合包");
    expect(textOf(dialog())).toContain("第 1 步，共 2 步 · 内容与清单");

    // 填写必填的整合包标识与清单地址
    setInputValue(inputByLabel("整合包标识"), "lotus-survival");
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    setInputValue(inputByLabel("自托管文件基址"), "https://pack.example.org/files/");

    // 切到纳入目录与文件，展开文件清单查看来源标注
    clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(2)')!);
    expect(textOf(dialog())).toContain("多人服务器列表（servers.dat）");
    clickEl(button("展开文件清单", dialog()));
    expect(textOf(dialog())).toContain("mods/sodium-fabric-0.6.0.jar");
    expect(textOf(dialog())).toContain("平台");
    expect(textOf(dialog())).toContain("自己托管");

    // 切到可选组与服务器，添加一组与一台服务器
    clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(3)')!);
    setInputValue(inputByLabel("组标识"), "opt-ui");
    setInputValue(inputByLabel("组名称"), "界面美化");
    clickEl(button("添加可选组", dialog()));
    expect(textOf(dialog())).toContain("界面美化");

    setInputValue(inputByLabel("服务器名称"), "莲花主服");
    setInputValue(inputByLabel("服务器地址"), "play.example.org:25565");
    clickEl(button("添加服务器", dialog()));
    expect(textOf(dialog())).toContain("play.example.org:25565");

    // 切到发布选项：有效期默认关闭
    clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(4)')!);
    const validSwitch = dialog().querySelector<HTMLElement>('[role="switch"]');
    expect(validSwitch?.getAttribute("aria-checked")).toBe("false");

    // 开启后填得过大：原位说明范围，不让进下一步；改关后放行
    clickEl(validSwitch!);
    setInputValue(inputByLabel("有效天数"), "3651");
    expect(textOf(dialog())).toContain("有效天数须为 1 至 3650 之间的整数");
    expect(button("下一步：密钥与发布", dialog()).getAttribute("aria-disabled")).toBe("true");
    clickEl(validSwitch!);

    // 进入第二步：密钥与发布
    clickEl(button("下一步：密钥与发布", dialog()));
    expect(textOf(dialog())).toContain("第 2 步，共 2 步 · 密钥与发布");
    expect(textOf(dialog())).toContain("导出成功前无法发布");
    expect(textOf(dialog())).toContain("重新订阅");

    // 填好输出目录与签名口令，但未导出备份前主按钮仍不可用
    setInputValue(inputByLabel("输出目标文件夹"), "D:\\PublishOut\\v1");
    const signPass = inputByLabel("签名口令");
    expect(signPass.type).toBe("password");
    setInputValue(signPass, "secret-123");
    const publishBtn = button("发布整合包", dialog());
    expect(publishBtn.getAttribute("aria-disabled")).toBe("true");

    // 口令输入均为 password 防回显；输入不一致时提示且创建按钮禁用
    const pass1 = inputByLabel("私钥口令");
    const pass2 = inputByLabel("确认私钥口令");
    expect(pass1.type).toBe("password");
    expect(pass2.type).toBe("password");
    setInputValue(pass1, "secret-123");
    setInputValue(pass2, "different");
    expect(textOf(dialog())).toContain("两次输入的口令不一致");
    expect(button("生成密钥并导出备份", dialog()).getAttribute("aria-disabled")).toBe("true");

    // 修正确认口令并通过保存对话框选择备份路径
    setInputValue(pass2, "secret-123");
    clickEl(button("选择保存位置", dialog()));
    await flush();
    expect(vi.mocked(pickSaveFile)).toHaveBeenCalledTimes(1);

    clickEl(button("生成密钥并导出备份", dialog()));
    await flush();
    expect(callsOf(ipc, "create_publisher_key")).toHaveLength(1);
    expect(textOf(dialog())).toContain("已导出备份");

    // 导出成功后主发布按钮可用
    expect(button("发布整合包", dialog()).getAttribute("aria-disabled")).toBeNull();

    // 执行发布并等待完成到结果页
    clickEl(button("发布整合包", dialog()));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
      await settle(20);
    });

    expect(callsOf(ipc, "publish_pack")).toHaveLength(1);
    expect(textOf(dialog())).toContain("发布完成：第 1 纪元 · 序号 1");
    expect(textOf(dialog())).toContain("#petalfall-key=");
    expect(textOf(dialog())).toContain("files/");

    // 复制订阅链接与打开输出文件夹
    clickEl(button("复制订阅链接", dialog()));
    await flush();
    expect(clipboardWrite).toHaveBeenCalledTimes(1);
    expect(textOf(dialog())).toContain("已复制订阅链接");

    clickEl(button("打开输出文件夹", dialog()));
    await flush();
    expect(callsOf(ipc, "reveal_in_folder")).toEqual([{ path: "D:\\PublishOut\\v1" }]);
  });

  it("底栏写出首条原因，点它换到所在分页并聚焦字段；出错的分页带标记，刚打开时不标红", async () => {
    // jsdom 没有 scrollIntoView
    const scrollIntoView = vi.fn();
    Object.defineProperty(Element.prototype, "scrollIntoView", { value: scrollIntoView, configurable: true, writable: true });
    try {
      await openInstanceAndModal();
      const reason = () => dialog().querySelector<HTMLElement>(`.${styles.footReason}`);
      const jump = () => clickEl(reason()!.querySelector("button")!);
      const tabs = () => [...dialog().querySelectorAll('[role="tab"]')].map(textOf);

      expect(textOf(reason()!)).toBe("请填写清单地址");
      expect(reason()!.dataset.flagged).toBeUndefined();
      expect(dialog().querySelector("[aria-invalid]")).toBeNull();
      expect(tabs()).toEqual(["基本信息与地址", "纳入目录与文件", "可选组与服务器", "发布选项与生命周期"]);

      // 清单地址空着就离开分页：那一页带上标记；推荐内存填错时在原位说明
      clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(4)')!);
      setInputValue(inputByLabel("推荐内存"), "abc");
      const memory = inputByLabel("推荐内存");
      expect(memory.getAttribute("aria-invalid")).toBe("true");
      expect(textOf(document.getElementById(memory.getAttribute("aria-describedby")!)!)).toBe("推荐内存须为 1 至 262144 之间的整数");
      expect(tabs()).toEqual(["基本信息与地址（有错误）", "纳入目录与文件", "可选组与服务器", "发布选项与生命周期（有错误）"]);
      expect(reason()!.dataset.flagged).toBe("true");

      jump();
      expect(document.activeElement).toBe(inputByLabel("清单地址"));
      expect(scrollIntoView.mock.contexts).toEqual([inputByLabel("清单地址")]);

      setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
      expect(textOf(reason()!)).toBe("推荐内存须为 1 至 262144 之间的整数");
      await flush();
      expect(tabs()[0]).toBe("基本信息与地址");
      jump();
      expect(document.activeElement).toBe(inputByLabel("推荐内存"));

      setInputValue(inputByLabel("推荐内存"), "4096");
      expect(reason()).toBeNull();

      // 第二步同样写出主按钮不可用的原因
      clickEl(button("下一步：密钥与发布", dialog()));
      expect(textOf(reason()!)).toBe("请先生成发布密钥并完成备份导出");
      expect(reason()!.querySelector("button")).toBeNull();
    } finally {
      Reflect.deleteProperty(Element.prototype, "scrollIntoView");
    }
  });

  it("生成密钥后未发布就关闭弹窗，再次打开时认出已有的发布密钥并带回配置，可直接发布", async () => {
    await openInstanceAndModal();
    setInputValue(inputByLabel("整合包标识"), "lotus-survival");
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));

    setInputValue(inputByLabel("私钥口令"), "secret-123");
    setInputValue(inputByLabel("确认私钥口令"), "secret-123");
    clickEl(button("选择保存位置", dialog()));
    await flush();
    clickEl(button("生成密钥并导出备份", dialog()));
    await flush();
    expect(textOf(dialog())).toContain("已导出备份");

    clickEl(button("取消", dialog()));
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    await openPublishModal();
    expect(inputByLabel("整合包标识").value).toBe("lotus-survival");
    expect(inputByLabel("清单地址").value).toBe("https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));
    expect(textOf(dialog())).toContain("第 1 纪元 · 上次序号 0");
    expect(textOf(dialog())).not.toContain("生成密钥并导出备份");

    setInputValue(inputByLabel("输出目标文件夹"), "D:\\PublishOut\\v1");
    setInputValue(inputByLabel("签名口令"), "secret-123");
    clickEl(button("发布整合包", dialog()));
    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
      await settle(20);
    });

    expect(callsOf(ipc, "create_publisher_key")).toHaveLength(1);
    expect(callsOf(ipc, "publish_pack")).toHaveLength(1);
    expect(textOf(dialog())).toContain("发布完成：第 1 纪元 · 序号 1");
  });

  it("从备份文件恢复后未发布就关闭弹窗，再次打开时认出恢复的发布密钥并带回配置", async () => {
    await openInstanceAndModal();
    setInputValue(inputByLabel("整合包标识"), "lotus-draft");
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));

    clickEl(button("从备份文件恢复", dialog()));
    setInputValue(inputByLabel("备份文件路径"), "D:\\Keys\\lotus-survival.petalfall-keys");
    setInputValue(inputByLabel("私钥口令"), "secret-123");
    setInputValue(inputByLabel("当前订阅链接"), "https://pack.example.org/manifest.json#petalfall-key=RWabc");
    clickEl(button("导入备份", dialog()));
    await flush();
    expect(textOf(dialog())).toContain("已从备份文件恢复发布密钥");
    expect(callsOf(ipc, "import_publisher_backup")[0]).toMatchObject({ id: ID, options: { pack_id: "lotus-draft" } });

    clickEl(button("取消", dialog()));
    await flush();
    expect(document.querySelector('[role="dialog"]')).toBeNull();

    await openPublishModal();
    expect(inputByLabel("整合包标识").value).toBe("lotus-survival");
    expect(inputByLabel("清单地址").value).toBe("https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));
    expect(textOf(dialog())).toContain("第 1 纪元 · 上次序号 3");
    expect(textOf(dialog())).not.toContain("生成密钥并导出备份");
  });

  it("整合包标识在本机已有发布密钥时，生成失败提示更换标识，而不是备份文件无法解析", async () => {
    seedMockPublisher("另一个实例", "lotus-survival", "old-pass");
    await openInstanceAndModal();

    setInputValue(inputByLabel("整合包标识"), "lotus-survival");
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    setInputValue(inputByLabel("自托管文件基址"), "https://pack.example.org/files/");
    clickEl(button("下一步：密钥与发布", dialog()));

    setInputValue(inputByLabel("私钥口令"), "secret-123");
    setInputValue(inputByLabel("确认私钥口令"), "secret-123");
    clickEl(button("选择保存位置", dialog()));
    await flush();
    clickEl(button("生成密钥并导出备份", dialog()));
    await flush();

    expect(callsOf(ipc, "create_publisher_key")).toHaveLength(1);
    expect(textOf(dialog())).toContain("生成发布密钥失败：本机已有此整合包标识的发布密钥，请更换整合包标识后重试");
    expect(textOf(dialog())).not.toContain("无法解析发布密钥备份文件");
  });

  it("已有发布密钥时提供换机恢复与备用密钥换钥入口，换钥后纪元递增", async () => {
    seedMockPublisher(ID, "lotus-survival", "old-pass");
    await openInstanceAndModal();

    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));

    expect(textOf(dialog())).toContain("第 1 纪元 · 上次序号 1");
    expect(button("从备份文件恢复", dialog())).toBeDefined();
    expect(button("用备用密钥换钥", dialog())).toBeDefined();

    // 展开换钥面板并完成换钥
    clickEl(button("用备用密钥换钥", dialog()));
    setInputValue(inputByLabel("原备份文件路径"), "D:\\Keys\\lotus-survival.petalfall-keys");
    const rotatePass = inputByLabel("私钥口令");
    expect(rotatePass.type).toBe("password");
    setInputValue(rotatePass, "old-pass");
    setInputValue(inputByLabel("新备份文件保存位置"), "D:\\Keys\\lotus-survival-e2.petalfall-keys");

    clickEl(button("执行换钥并导出新备份", dialog()));
    await flush();

    expect(callsOf(ipc, "rotate_publisher_key")).toHaveLength(1);
    expect(textOf(dialog())).toContain("第 2 纪元 · 上次序号 0");
  });

  it("预览返回 blocked 时展示阻止原因并保持主按钮不可用", async () => {
    ipc.overrides.set(
      "preview_pack_publish",
      (): PublishPreviewWire => ({
        instance_id: ID,
        minecraft: "1.21.1",
        loader: null,
        entries: [],
        files: [],
        saved: null,
        publisher: null,
        blocked: { code: "modpack_export_unsupported", message: "实例尚未安装完整，请修复后再导出", detail: { id: ID, reason: "incomplete" } },
      }),
    );
    await openInstanceAndModal();
    expect(textOf(dialog())).toContain("当前无法发布此实例：实例尚未安装完整，请修复后再导出");
    expect(button("下一步：密钥与发布", dialog()).getAttribute("aria-disabled")).toBe("true");
  });

  it("预览读取失败时展示错误与重试按钮", async () => {
    let failedOnce = false;
    const origPreview = previewPackPublish;
    ipc.overrides.set("preview_pack_publish", () => {
      if (!failedOnce) {
        failedOnce = true;
        throw new IpcError("io", "磁盘暂时不可读");
      }
      return origPreview(ID);
    });
    await openInstanceAndModal();
    expect(textOf(dialog())).toContain("无法读取发布预览");
    expect(textOf(dialog())).toContain("磁盘暂时不可读");
    expect(button("重试", dialog())).toBeDefined();
  });

  it("取消发布触发 cancelled 错误时回到发布步骤且不显示红色失败提示", async () => {
    seedMockPublisher(ID, "lotus-cancel", "my-pass");
    await openInstanceAndModal();
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));
    await flush();

    // 填入输出目标文件夹与签名口令，然后模拟后端返回 cancelled
    setInputValue(inputByLabel("输出目标文件夹"), "D:\\Out\\cancel-test");
    setInputValue(inputByLabel("签名口令"), "my-pass");
    ipc.overrides.set("publish_pack", () => {
      throw new IpcError("cancelled", "已取消");
    });

    clickEl(button("发布整合包", dialog()));
    await flush();

    // 回到发布页（可见「发布整合包」按钮），且不显示红色失败报错
    expect(button("发布整合包", dialog())).toBeDefined();
    expect(textOf(dialog())).not.toContain("发布整合包失败");
  });

  it("服主填的内容写不进清单时写明是哪一项，不用订阅一侧「请联系服主」的说法", async () => {
    seedMockPublisher(ID, "lotus-refused", "my-pass");
    await openInstanceAndModal();
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));
    await flush();

    setInputValue(inputByLabel("输出目标文件夹"), "D:\\Out\\refused");
    setInputValue(inputByLabel("签名口令"), "my-pass");
    const message = "整合包清单不合规：pack.name 不能包含控制字符";
    ipc.overrides.set("publish_pack", () => {
      throw new IpcError("signed_manifest_invalid", message, { reason: "control_char", field: "pack_name", text: "莲华\t生存" });
    });

    clickEl(button("发布整合包", dialog()));
    await flush();

    expect(textOf(dialog())).toContain(`发布整合包失败：${message}`);
    expect(textOf(dialog())).not.toContain("请联系服主");
  });

  it("事件监听注册失败时不卡死在发布进行中，回到发布页并提示失败原因", async () => {
    seedMockPublisher(ID, "lotus-listen-fail", "my-pass");
    await openInstanceAndModal();
    setInputValue(inputByLabel("清单地址"), "https://pack.example.org/manifest.json");
    clickEl(button("下一步：密钥与发布", dialog()));
    await flush();

    setInputValue(inputByLabel("输出目标文件夹"), "D:\\Out\\listen-fail");
    setInputValue(inputByLabel("签名口令"), "my-pass");

    const tasksMod = await import("../../ipc/tasks");
    vi.spyOn(tasksMod, "onCoreEvent").mockRejectedValueOnce(new Error("事件通道不可用"));

    clickEl(button("发布整合包", dialog()));
    await flush();

    expect(button("发布整合包", dialog())).toBeDefined();
    expect(textOf(dialog())).toContain("发布整合包失败");
    expect(textOf(dialog())).toContain("事件通道不可用");
  });

  it("纳入的文件里有作者不允许第三方分发的 CurseForge 文件时，文件汇总下面按纳入的数量显示说明", async () => {
    ipc.overrides.set("preview_pack_publish", () =>
      restrictedPreview([
        { path: "mods/a.jar", size: 1024, source: "platform", group: null, restricted: true },
        { path: "mods/b.jar", size: 1024, source: "platform", group: null, restricted: true },
        { path: "mods/c.jar", size: 1024, source: "platform", group: null, restricted: false },
        { path: "mods/d.jar", size: 1024, source: "owner", group: null, restricted: false },
        { path: "shaderpacks/e.zip", size: 1024, source: "platform", group: null, restricted: true },
      ]),
    );
    await openInstanceAndModal();
    clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(2)')!);

    const summary = [...dialog().querySelectorAll("p")].find((p) => textOf(p) === "共 4 个文件 · 来自平台 3 个 · 自己托管 1 个");
    expect(summary).toBeDefined();
    const note = [...dialog().querySelectorAll<HTMLElement>("[data-tone]")].find((el) => textOf(el) === RESTRICTED_NOTE_2);
    expect(note?.getAttribute("data-tone")).toBe("info");
    expect(summary!.compareDocumentPosition(note!) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();

    // 纳入光影目录后，其中的文件一并计入
    clickEl(button("光影（shaderpacks）", dialog()));
    await flush();
    expect(textOf(dialog())).toContain("其中 3 个文件的作者不允许启动器直接下载。");
    expect(textOf(dialog())).not.toContain("其中 2 个文件");

    // 两个目录都不纳入时不显示
    clickEl(button("Mod（mods）", dialog()));
    clickEl(button("光影（shaderpacks）", dialog()));
    await flush();
    expect(textOf(dialog())).toContain("共 0 个文件");
    expect(textOf(dialog())).not.toContain("作者不允许启动器直接下载");
  });

  it("实例有 TaCZ 枪包时纳入目录里有「TaCZ 枪包（tacz）」一行，默认纳入且受管，取消勾选后其中的文件不再计入", async () => {
    await openInstanceAndModal();
    clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(2)')!);

    const taczRow = () => button("TaCZ 枪包（tacz）", dialog());
    const taczPolicy = () => button("tacz 的同步策略", dialog());
    expect(taczRow().getAttribute("aria-checked")).toBe("true");
    expect(textOf(taczRow().closest("li")!)).toContain("1 个文件 · 120 MB");
    expect(textOf(taczPolicy())).toBe("受管（managed）");
    expect(textOf(dialog())).toContain("共 10 个文件 · 来自平台 3 个 · 自己托管 7 个");
    clickEl(button("展开文件清单", dialog()));
    expect(textOf(dialog())).toContain("tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip");

    clickEl(taczRow());
    await flush();
    expect(taczRow().getAttribute("aria-checked")).toBe("false");
    expect(taczPolicy().disabled).toBe(true);
    expect(textOf(dialog())).toContain("共 9 个文件 · 来自平台 3 个 · 自己托管 6 个");
    expect(textOf(dialog())).not.toContain("tacz/[Tacz1.1.7+]CIBR_GunsPack_v0.3_1.1.7.zip");
  });

  it("预览里没有作者不允许第三方分发的 CurseForge 文件时不显示说明", async () => {
    ipc.overrides.set("preview_pack_publish", () =>
      restrictedPreview([
        { path: "mods/c.jar", size: 1024, source: "platform", group: null, restricted: false },
        { path: "mods/d.jar", size: 1024, source: "owner", group: null, restricted: false },
      ]),
    );
    await openInstanceAndModal();
    clickEl(dialog().querySelector<HTMLElement>('[role="tab"]:nth-child(2)')!);

    expect(textOf(dialog())).toContain("共 2 个文件 · 来自平台 1 个 · 自己托管 1 个");
    expect(textOf(dialog())).not.toContain("作者不允许启动器直接下载");
  });

  it("发布进行到核对平台文件一步时，阶段文字为「核对平台文件」", async () => {
    seedMockPublisher(ID, "lotus-phase", "my-pass");
    await openInstanceAndModal();
    clickEl(button("下一步：密钥与发布", dialog()));
    await flush();
    setInputValue(inputByLabel("输出目标文件夹"), "D:\\Out\\phase");
    setInputValue(inputByLabel("签名口令"), "my-pass");

    clickEl(button("发布整合包", dialog()));
    await flush();
    expect(textOf(dialog())).toContain("计算文件哈希");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(MOCK_STEP_MS);
      await settle(20);
    });
    expect(textOf(dialog())).toContain("核对平台文件");
    expect(textOf(dialog())).not.toContain("Modrinth 平台文件");
    expect(textOf(dialog())).not.toContain("计算文件哈希");

    await act(async () => {
      await vi.advanceTimersByTimeAsync(1500);
      await settle(20);
    });
    expect(textOf(dialog())).toContain("发布完成：第 1 纪元 · 序号 2");
  });
});
