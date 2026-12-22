// @vitest-environment jsdom
// @module-tag heavy-page
// 存档备份列表弹窗的读取占位与增删：读取中先占住副标题与列表的位置（等待期不可见），删除成功后那一行一直转圈，
// 直到重读回来的列表里没有它、整行退场；列表与空状态互换时旧的原地淡出。
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { act, type ReactNode } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { stubCanvas } from "../../art/illustrations/test-canvas";
import { SLOW_LOADING_HINT } from "../../copy/flows";
import { IpcError } from "../../ipc/errors";
import type { InstanceContentDto, InstanceDto, WorldBackupDto, WorldBackupListDto } from "../../ipc/instances";
import { OverlayRoot } from "../../shell/overlay";
import { ShellProvider, useNav, type NavApi } from "../../shell/shell";
import { AppearanceProvider, DEFAULT_APPEARANCE } from "../../state/appearance";
import { LauncherProvider } from "../../state/launcher";
import { routeKey } from "../../state/route";
import { render, stubMatchMedia, stubResizeObserver, type Rendered } from "../../test/dom";
import type { IpcRecorder } from "../../test/fake-bridge";
import { bootOverrides, callsOf, deferred, instanceDto, resetRecorder, settle, type Deferred } from "../../test/launcher";
import { RemoteImageProvider } from "../../ui/remote-image";
import InstancePage from "./index";
import styles from "./instance.module.css";
import { recoverLockReason, worldLockReasons, type WorldLockInput } from "./WorldBackupsModal";

const ipc = vi.hoisted((): IpcRecorder => ({ calls: [], overrides: new Map() }));
vi.mock("../../ipc/bridge", async (orig) => (await import("../../test/fake-bridge")).fakeBridge(await orig(), ipc));

const ID = "樱花生存";
const NOW = new Date(2026, 9, 31, 12, 0, 0).getTime();
const HOUR = 3600 * 1000;
const DAY = 24 * HOUR;
const MB = 1024 * 1024;
const TITLE = "「新世界」的备份";

let view: Rendered | undefined;
let nav: NavApi;
let instances: InstanceDto[];
let list: WorldBackupListDto;

function backup(file: string, kind: WorldBackupDto["kind"], createdAt: number, sizeBytes: number): WorldBackupDto {
  return { file, kind, created_at: createdAt, size_bytes: sizeBytes, level_name: "新世界" };
}

function contentDto(): InstanceContentDto {
  return {
    resource_packs: [],
    shader_packs: [],
    worlds: [{ dir_name: "w2", level_status: "ok", level_error: null, name: "新世界", mode: "survival", last_played: NOW - 60_000, game_version: null, size_bytes: 2 * MB, modified_at: null }],
  };
}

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
          <RemoteImageProvider resolve={(url) => Promise.resolve(url)}>
            {children}
            <OverlayRoot />
          </RemoteImageProvider>
        </ShellProvider>
      </LauncherProvider>
    </AppearanceProvider>
  );
}

const flush = () =>
  act(async () => {
    await settle(20);
  });

const advance = (ms: number) =>
  act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });

function textOf(node: Node): string {
  const t = node.textContent;
  if (t === null) throw new Error("节点没有文本内容");
  return t;
}

function button(name: string, root: ParentNode = document): HTMLButtonElement {
  const found = [...root.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.getAttribute("aria-label") === name || b.textContent === name);
  if (found === undefined) throw new Error(`找不到按钮 ${name}`);
  return found;
}

function backupsDialog(): HTMLElement {
  const found = [...document.querySelectorAll<HTMLElement>('[role="dialog"]')].find((d) => d.querySelector("h2")?.textContent === TITLE);
  if (found === undefined) throw new Error("备份列表弹窗没有打开");
  return found;
}

/** 在场的行：删掉的那一行、换成空状态的整个列表还在原地淡出，自己或外层已经标了 inert。 */
const rows = () => [...backupsDialog().querySelectorAll("li")].filter((li) => li.closest("[inert]") === null);

/** 标题下那一行：读取中是骨架（data-pending），读到后是文字；没有这一行为 null。 */
const subtitleLine = () => backupsDialog().querySelector<HTMLElement>("h2 + p");

/** 列表区的读取占位层（等待期带 data-pending，亮出后摘掉）。 */
function skeletonLayer(): HTMLElement | null {
  const row = backupsDialog().querySelector(`.${styles.backupSkeletonRow}`);
  return row === null ? null : row.closest<HTMLElement>('[aria-hidden="true"]');
}

async function openBackups() {
  view = render(
    <Providers>
      <Probe />
      <Routed />
    </Providers>,
  );
  await flush();
  act(() => nav.go({ page: "instance", id: ID, tab: "overview" }));
  await flush();
  act(() => button("「新世界」的更多操作").click());
  const item = [...document.querySelectorAll<HTMLElement>('[role="menuitem"]')].find((el) => textOf(el) === "查看备份");
  if (item === undefined) throw new Error("菜单里没有「查看备份」");
  act(() => item.click());
  await flush();
}

// 没改写的命令落到假后端，它第一次用到时才动态引入：先引入好，免得用例过不过取决于前面有没有别的用例跑过
beforeAll(async () => {
  await import("../../ipc/mock");
});

beforeEach(() => {
  vi.useFakeTimers({ now: NOW });
  resetRecorder(ipc);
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
  instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }] })];
  list = {
    world: "w2",
    scope: "instance",
    dir: `D:/Games/.minecraft/.petalfall/backups/instances/${ID}/w2`,
    backups: [backup("b-old.zip", "auto", NOW - 3 * DAY, 300 * MB), backup("b-new.zip", "auto", NOW - 2 * HOUR, 412 * MB), backup("b-mid.zip", "manual", NOW - DAY, 405 * MB)],
    total_bytes: 1117 * MB,
  };
  bootOverrides(ipc, { instances });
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
  ipc.overrides.set("list_instance_content", () => contentDto());
  ipc.overrides.set("last_crash", () => null);
  ipc.overrides.set("last_launch_log", () => null);
  ipc.overrides.set("get_upgrade_record", () => null);
  ipc.overrides.set("list_world_backups", () => list);
  ipc.overrides.set("delete_world_backup", (args) => {
    const kept = list.backups.filter((b) => b.file !== args.file);
    list = { ...list, backups: kept, total_bytes: kept.reduce((sum, b) => sum + b.size_bytes, 0) };
    return null;
  });
});

afterEach(() => {
  view?.unmount();
  view = undefined;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("存档备份列表弹窗：读取占位", () => {
  it("读取中：副标题先占一行骨架，列表先占住 3 行的位置但不可见；过了等待期骨架亮出，读到后列表与副标题一起换上", async () => {
    const pending = deferred<WorldBackupListDto>();
    ipc.overrides.set("list_world_backups", () => pending.promise);
    await openBackups();
    expect(subtitleLine()?.hasAttribute("data-pending")).toBe(true);
    const layer = skeletonLayer();
    if (layer === null) throw new Error("读取中没有占位");
    expect(layer.hasAttribute("data-pending")).toBe(true);
    expect(layer.querySelectorAll(`.${styles.backupSkeletonRow}`)).toHaveLength(3);
    // 占位不用 li：列表行按 li 数
    expect(backupsDialog().querySelectorAll("li")).toHaveLength(0);

    await advance(300);
    expect(layer.hasAttribute("data-pending")).toBe(false);
    await act(async () => {
      pending.resolve(list);
      await settle(20);
    });
    // 骨架亮出后至少停留一会儿：读到了也等满，副标题与列表同时换上
    expect(rows()).toHaveLength(0);
    expect(subtitleLine()?.hasAttribute("data-pending")).toBe(true);
    await advance(300);
    expect(rows()).toHaveLength(3);
    expect(subtitleLine()?.hasAttribute("data-pending")).toBe(false);
    expect(textOf(subtitleLine() as HTMLElement)).toBe("3 份 · 共 1.1 GB");
  });

  it("读了很久：骨架下面出现「比平时慢一些」，它不在骨架的不可见层里", async () => {
    ipc.overrides.set("list_world_backups", () => new Promise(() => undefined));
    await openBackups();
    expect(textOf(backupsDialog())).not.toContain(SLOW_LOADING_HINT);
    await advance(10_000);
    const hint = [...backupsDialog().querySelectorAll("p")].find((p) => textOf(p) === SLOW_LOADING_HINT);
    if (hint === undefined) throw new Error("没有慢提示");
    expect(hint.closest('[aria-hidden="true"]')).toBeNull();
  });

  it("读不到列表：标题下不留副标题那一行，原位报错", async () => {
    ipc.overrides.set("list_world_backups", () => {
      throw new IpcError("json_file_invalid", "index.json 不是合法的 JSON", { path: "D:/b/index.json" });
    });
    await openBackups();
    expect(textOf(backupsDialog())).toContain("无法读取备份列表");
    expect(subtitleLine()).toBeNull();
  });
});

describe("存档备份列表弹窗：骨架行高", () => {
  const here = dirname(fileURLToPath(import.meta.url));
  const read = (path: string) => readFileSync(join(here, path), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");

  /** 选择器恰好是 selector 的那条规则的声明，空白压成一个空格；没有这条规则时报错。 */
  function declarations(css: string, selector: string): string {
    for (const rule of css.matchAll(/([^{}]+)\{([^}]*)\}/g)) {
      if (rule[1].replace(/\s+/g, " ").trim() === selector) return rule[2].replace(/\s+/g, " ").trim();
    }
    throw new Error(`样式表里没有 ${selector} 的规则`);
  }

  it("三行骨架与贴边列表的三行同高：列表的分隔线画在行（56）之外的 li 上，骨架的分隔线也加在 56 之外", () => {
    const list = read("../../ui/ListRow.module.css");
    expect(declarations(list, ".row")).toContain("--row-height: 56px;");
    expect(declarations(list, '.list[data-variant="flush"] > .item:not([inert]) ~ .item:not([inert])')).toContain("border-top: 1px solid var(--sk-line);");

    const own = read("./instance.module.css");
    const row = declarations(own, ".backupSkeletonRow");
    expect(row).toContain("min-height: 56px;");
    // border-box 会把分隔线算进 56：第二、三行各矮 1px，内容换上时下面的注记位移 2px
    expect(row).not.toContain("box-sizing");
    expect(row).not.toMatch(/padding: [^0]/);
    expect(declarations(own, ".backupSkeletonRow + .backupSkeletonRow")).toContain("border-top: 1px solid var(--sk-line);");
  });
});

describe("存档备份列表弹窗：增删", () => {
  it("删除成功、列表还没重读回来：这一行接着转圈；重读回来后这一行退场，其余行留下", async () => {
    await openBackups();
    expect(rows()).toHaveLength(3);
    const reread: Deferred<WorldBackupListDto> = deferred();
    ipc.overrides.set("list_world_backups", () => reread.promise);
    const remove = button("删除 2026年10月31日 10:00 的备份", backupsDialog());
    act(() => remove.click());
    await flush();
    expect(callsOf(ipc, "delete_world_backup")).toEqual([{ id: ID, world: "w2", file: "b-new.zip" }]);
    expect(callsOf(ipc, "list_world_backups")).toHaveLength(2);
    // 删除请求已经成功回来，但列表还没换：按钮不先复原成可点
    expect(remove.getAttribute("aria-busy")).toBe("true");

    await act(async () => {
      reread.resolve(list);
      await settle(20);
    });
    expect(rows()).toHaveLength(2);
    expect(remove.closest("li")?.hasAttribute("inert")).toBe(true);
    expect(textOf(subtitleLine() as HTMLElement)).toBe("2 份 · 共 705 MB");
  });

  it("删掉最后一份：列表原地淡出（不可交互），换上空状态，副标题说还没有备份", async () => {
    list = { ...list, backups: [list.backups[1]], total_bytes: 412 * MB };
    await openBackups();
    const row = rows()[0];
    act(() => button("删除 2026年10月31日 10:00 的备份", backupsDialog()).click());
    await flush();
    expect(rows()).toHaveLength(0);
    expect(row.closest("[inert]")).not.toBeNull();
    // 空状态的标题与副标题都写「还没有备份」
    const empty = [...backupsDialog().querySelectorAll("p")].filter((p) => textOf(p) === "暂无备份" && p.closest("[inert]") === null);
    expect(empty).toHaveLength(2);
    expect(textOf(subtitleLine() as HTMLElement)).toBe("暂无备份");
  });
});

describe("存档备份与恢复的禁用原因：复制与升级游戏版本", () => {
  const idle: WorldLockInput = {
    name: ID,
    status: "ready",
    activity: null,
    sessionActive: false,
    repairTask: false,
    upgradeTask: false,
    worldTask: false,
    savesExport: false,
    autoBackup: false,
  };
  const both = (reason: string) => ({ backup: reason, restore: reason });

  it("实例正在复制：备份与恢复都写「正在复制」，压过排着的存档任务", () => {
    expect(worldLockReasons({ ...idle, activity: "cloning" })).toEqual(both("「樱花生存」正在复制，完成后请重试"));
    expect(worldLockReasons({ ...idle, activity: "cloning", worldTask: true })).toEqual(both("「樱花生存」正在复制，完成后请重试"));
    // 移动仍排在复制前面说
    expect(worldLockReasons({ ...idle, activity: "moving" })).toEqual(both("「樱花生存」正在移动到其他游戏目录，完成后请重试"));
  });

  it("升级游戏版本：后端报 upgrading，或任务表里排着升级任务而后端还没报，都写「正在升级游戏版本」；补全任务排在前面说", () => {
    const upgrading = both("「樱花生存」正在升级游戏版本，完成后请重试");
    expect(worldLockReasons({ ...idle, status: "installing", activity: "upgrading" })).toEqual(upgrading);
    expect(worldLockReasons({ ...idle, status: "installing", upgradeTask: true })).toEqual(upgrading);
    expect(worldLockReasons({ ...idle, status: "installing" })).toEqual(both("「樱花生存」正在安装，完成后请重试"));
    expect(worldLockReasons({ ...idle, status: "installing", repairTask: true, upgradeTask: true })).toEqual(both("「樱花生存」正在修复，完成后请重试"));
    // 游戏在跑时照旧说游戏
    expect(worldLockReasons({ ...idle, status: "installing", activity: "upgrading", sessionActive: true }).restore).toBe("游戏退出后才能恢复");
  });

  it("「从备份恢复」：只看安装、改名、删除、移动、复制这把锁，安装类任务与存档行同样细分成修复、升级游戏版本", () => {
    expect(recoverLockReason({ ...idle, status: "installing", activity: "repairing" }, "installing")).toBe("「樱花生存」正在修复，完成后请重试");
    expect(recoverLockReason({ ...idle, status: "installing", repairTask: true }, "installing")).toBe("「樱花生存」正在修复，完成后请重试");
    expect(recoverLockReason({ ...idle, status: "installing", activity: "upgrading" }, "installing")).toBe("「樱花生存」正在升级游戏版本，完成后请重试");
    expect(recoverLockReason({ ...idle, status: "installing", upgradeTask: true }, "installing")).toBe("「樱花生存」正在升级游戏版本，完成后请重试");
    expect(recoverLockReason({ ...idle, status: "installing" }, "installing")).toBe("「樱花生存」正在安装，完成后请重试");
    expect(recoverLockReason({ ...idle, activity: "renaming" }, "renaming")).toBe("「樱花生存」正在重命名，完成后请重试");
    // 存档在备份、游戏在运行都不挡打开：弹窗里的恢复按钮自己再看存档行的锁
    expect(recoverLockReason({ ...idle, activity: "backing_up", worldTask: true }, null)).toBeUndefined();
  });

  it("弹窗里：后端报实例正在复制时「备份存档」带原因禁用，点了不发备份", async () => {
    instances = [instanceDto(ID, { loaders: [{ kind: "fabric", version: "0.16.10" }], activity: "cloning" })];
    await openBackups();
    const start = button("备份存档", backupsDialog());
    expect(start.getAttribute("aria-disabled")).toBe("true");
    act(() => {
      start.dispatchEvent(new PointerEvent("pointerover", { bubbles: true, relatedTarget: document.body }));
    });
    await advance(1000);
    const tip = [...document.querySelectorAll<HTMLElement>('[role="tooltip"]')].at(-1);
    if (tip === undefined) throw new Error("悬停后没有提示气泡");
    expect(textOf(tip)).toBe("「樱花生存」正在复制，完成后请重试");
    act(() => start.click());
    await flush();
    expect(callsOf(ipc, "backup_world")).toEqual([]);
  });
});
