// 状态容器测试的替身与样本：可计数、可逐条改写结果的 IPC 桥，以及 DTO 样本。只被 *.test.ts(x) 引用。
//
// 替身桥本身在 fake-bridge.ts（vi.mock 的工厂只能引入不依赖被替换模块的文件）。

import { vi } from "vitest";
import type { AccountDto } from "../ipc/accounts";
import type { ConfigDto } from "../ipc/config";
import { CANCELLED_ERROR_CODE, IpcError } from "../ipc/errors";
import type { BrokenReasonDto, InstanceDto } from "../ipc/instances";
import type { RunningGameDto, RunningGameInfoDto } from "../ipc/launch";
import { clearMockEventListeners, emitMockEvent } from "../ipc/mock/events";
import type { MemoryAdviceDto } from "../ipc/system";
import type { TaskRecordDto } from "../ipc/tasks";
import { resources } from "../state/resource";
import { LauncherStore } from "../state/store";
import type { IpcArgs, IpcRecorder } from "./fake-bridge";

export type { IpcArgs, IpcRecorder } from "./fake-bridge";

/** 每个用例之前：清掉记录、改写、事件订阅与资源缓存。 */
export function resetRecorder(ipc: IpcRecorder): void {
  ipc.calls.length = 0;
  ipc.overrides.clear();
  clearMockEventListeners();
  resources.clear();
}

export function callsOf(ipc: IpcRecorder, cmd: string): IpcArgs[] {
  return ipc.calls.filter((c) => c.cmd === cmd).map((c) => c.args);
}

export function emit(event: string, payload: unknown): void {
  emitMockEvent(event, payload);
}

export interface Deferred<T> {
  promise: Promise<T>;
  resolve(value: T): void;
  reject(error: unknown): void;
}

export function deferred<T>(): Deferred<T> {
  let resolve!: (value: T) => void;
  let reject!: (error: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

export const cancelledError = (): IpcError => new IpcError(CANCELLED_ERROR_CODE, "已取消");

export function accountDto(overrides: Partial<AccountDto> = {}): AccountDto {
  return {
    uuid: "00000000-0000-0000-0000-00000000a001",
    name: "Steve",
    account_type: "offline",
    auth_server: null,
    server_url: null,
    username: null,
    added_at: 1_700_000_000_000,
    status: "ok",
    last_verified_at: null,
    ...overrides,
  };
}

/** 版本 JSON 读不出来的损坏原因；message 与后端 Io 错误的写法一致。界面上写成「无法读取版本 JSON：<message>」。 */
export function unreadableJson(path: string, cause: string): Extract<BrokenReasonDto, { kind: "unreadable" }> {
  return { kind: "unreadable", message: `文件 IO 失败: ${path}：${cause}`, path, cause };
}

export function instanceDto(id: string, overrides: Partial<InstanceDto> = {}): InstanceDto {
  return {
    id,
    status: "ready",
    broken_reason: null,
    unrepairable: null,
    mc_version: "1.21.1",
    loaders: [],
    release_type: "release",
    is_release: true,
    java_major: 21,
    quick_play: { singleplayer: true, multiplayer: true },
    mod_count: 0,
    world_count: 0,
    resource_pack_count: 0,
    isolated: false,
    name_on_java_path: true,
    memory_mb: null,
    isolation: "follow_global",
    description: null,
    cover: null,
    cover_image: null,
    cover_image_hue: null,
    background: "follow",
    background_image: null,
    modpack: null,
    modpack_error: null,
    last_crash_at: null,
    last_crash_error: null,
    settings_error: null,
    incomplete: null,
    created_at: 1_700_000_000_000,
    activity: null,
    used_by: null,
    base_busy: null,
    playtime_min: 0,
    last_played_at: null,
    play_error: null,
    dir_error: null,
    ...overrides,
  };
}

/** 32 GB 的机器上装了加载器、2 个 Mod、带 Distant Horizons 的实例：需要与建议都是 6 GB，没被封顶。 */
export function memoryAdviceDto(overrides: Partial<MemoryAdviceDto> = {}): MemoryAdviceDto {
  return {
    total_mb: 32768,
    available_mb: 16000,
    version_id: null,
    need_mb: 6144,
    limit: { mb: 32768, reason: "physical" },
    recommended_mb: 6144,
    factors: [
      { kind: "base", loader: "modded", mb: 2765 },
      { kind: "mods", count: 2, mb: 40 },
      { kind: "distant_horizons", floor_mb: 6144 },
    ],
    ...overrides,
  };
}

export function configDto(overrides: Partial<ConfigDto> = {}): ConfigDto {
  return {
    game_dir: "D:/Games/.minecraft",
    default_game_dir: "D:/Games/.minecraft",
    data_dir: "D:/Games/data",
    download_source: "auto",
    version_list_source: "auto",
    download_concurrency: 64,
    limit_download_speed: false,
    download_speed_limit: 4 * 1024 * 1024,
    memory: { max_mb: 4096, min_mb: null, auto: true },
    isolation_policy: "mod_loaders_and_non_release",
    has_client_id: true,
    microsoft_login_available: true,
    auto_download_java: true,
    download_restricted_curseforge_files: false,
    watch_downloads_for_curseforge_files: false,
    default_java: "auto",
    after_launch: "keep",
    check_updates: true,
    cache_directory: null,
    selected_version: null,
    skipped_update_version: null,
    notified_update_version: null,
    language: "zh-CN",
    extra_java_paths: [],
    prefer_dedicated_gpu: false,
    skip_accessibility_onboarding: true,
    follow_system_game_language: true,
    new_instance_template: true,
    default_resolution: null,
    default_fullscreen: false,
    global_jvm_args: [],
    global_env_vars: [],
    shared_screenshots: false,
    world_backup: { auto: true, keep_per_world: 5, max_total_gb: 20 },
    proxy_mode: "system",
    proxy_host: "",
    proxy_port: null,
    ...overrides,
  };
}

/** 关闭前启动、这次打开后接回的一局：「生存」，进程比会话日志晚起来 9 秒。 */
export function runningGameInfo(overrides: Partial<RunningGameInfoDto> = {}): RunningGameInfoDto {
  return {
    session_id: "reattach-4242-133000000000000000",
    version_id: "生存",
    pid: 4242,
    started_at: 1_719_999_000_000,
    running_since: 1_719_999_009_000,
    offline: false,
    reattached: true,
    account: { uuid: "00000000-0000-0000-0000-00000000a001", name: "Steve", account_type: "microsoft" },
    ...overrides,
  };
}

export interface BootData {
  accounts?: AccountDto[];
  /** 缺省为 accounts 的第一个；显式 null 表示没有当前账户。 */
  current?: AccountDto | null;
  instances?: InstanceDto[];
  pins?: string[];
  journal?: TaskRecordDto[];
  /** 任务日志已落盘的序号，缺省为 0。 */
  journalSeq?: number;
  firstRun?: boolean;
  config?: ConfigDto;
  /** 开机时问到的运行中游戏，缺省为没有游戏、也没有读不出的记录。 */
  runningGame?: RunningGameDto;
}

/** 首查的六个切片、开机找回运行中的游戏与常用写命令改写成确定的样本。 */
export function bootOverrides(ipc: IpcRecorder, data: BootData = {}): void {
  const accounts = data.accounts === undefined ? [accountDto()] : data.accounts;
  const current = data.current === undefined ? (accounts.length === 0 ? null : accounts[0]) : data.current;
  ipc.overrides.set("get_config", () => (data.config === undefined ? configDto() : data.config));
  ipc.overrides.set("list_accounts", () => accounts);
  ipc.overrides.set("current_account", () => current);
  ipc.overrides.set("list_instances", () => (data.instances === undefined ? [instanceDto("生存"), instanceDto("创造")] : data.instances));
  ipc.overrides.set("get_sidebar_pins", () => (data.pins === undefined ? [] : data.pins));
  ipc.overrides.set("load_task_journal", () => ({
    seq: data.journalSeq === undefined ? 0 : data.journalSeq,
    tasks: data.journal === undefined ? [] : data.journal,
  }));
  ipc.overrides.set("is_first_run", () => (data.firstRun === undefined ? false : data.firstRun));
  ipc.overrides.set("running_game", (): RunningGameDto => (data.runningGame === undefined ? { games: [], broken_records: [] } : data.runningGame));
  ipc.overrides.set("save_task_journal", () => null);
  ipc.overrides.set("update_config", () => null);
}

/** 假定时器下把排队的微任务与零延时定时器都跑完。 */
export async function settle(rounds = 10): Promise<void> {
  for (let i = 0; i < rounds; i++) await vi.advanceTimersByTimeAsync(0);
}

/** 建一个状态容器并跑完首查。要求已启用假定时器。 */
export async function startedStore(): Promise<LauncherStore> {
  const store = new LauncherStore();
  store.start();
  await settle();
  return store;
}
