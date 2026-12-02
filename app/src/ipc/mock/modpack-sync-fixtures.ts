// 整合包就地更新在假后端里用的版本表：Modrinth 上的 Fabulously Optimized（工程 1KVo5zza）。
// 发现页的工程目录（catalog）只有 6.4.1 与 5.12.0 两版，没有同一条线上的新版本，目录还被发现页的测试用着，所以另起这一份；
// 那两版的版本号、发布时刻、游戏版本、加载器与 Mod 数都从目录里取，导入后实例里的样子与这里的文件清单对得上。
//
// 1.21.1 这条线上依次是 6.3.0、6.4.1、6.5.0（Mod 新增 1、更新 3、移除 1，加载器 0.16.9 → 0.16.10）、
// 6.5.1（覆盖文件里多一个 mods/ 下的 jar，更新前要确认）、6.6.0-beta.1（测试版）；7.0.0 面向 1.21.4（另一条线）；
// 5.12.0 面向 1.20.1。Mod 文件名沿用导入时的写法 <slug>-mod-NNN.jar。文件内容用「落点#修订」标识：
// 两版里同一落点的标识相同即内容相同。

import type { ModpackVersionBriefDto, PackLoader } from "../modpack";
import type { FileProvenance } from "../modpack-sync";
import type { ModLoader } from "../mods";
import { findMockVersion } from "./catalog";

export const FO_PROJECT_ID = "1KVo5zza";
export const FO_SLUG = "fabulously-optimized";
const FO_TITLE = "Fabulously Optimized";

/** 平台上版本的状态：unlisted 是作者收起（按 id 还查得到，版本列表里没有）。 */
export type MockPlatformStatus = "listed" | "unlisted";

export interface MockSyncFile {
  /** 落点，相对实例目录。 */
  path: string;
  size: number;
  /** 内容标识：同一落点在两个版本里相同即内容相同。 */
  hash: string;
  provenance: Exclude<FileProvenance, "unknown">;
  project_id: string | null;
  title: string | null;
}

export interface MockSyncVersion {
  brief: ModpackVersionBriefDto;
  status: MockPlatformStatus;
  minecraft: string;
  loader: PackLoader;
  packBytes: number;
  sha512: string;
  files: readonly MockSyncFile[];
}

const MOD_SIZE = 262_144;
const CONFIG_SIZE = 4_096;

/** 编号对应的 Mod 名与工程 id；没有工程 id 的按编号造一个（假后端不托管工程详情，Mod 页也不按它查）。 */
const MOD_TITLES: Readonly<Record<number, readonly [title: string, projectId: string | null]>> = {
  1: ["Sodium", "AANobbMI"],
  2: ["Lithium", "gvQqBUqZ"],
  3: ["Fabric API", "P7dR8mSH"],
  4: ["Iris Shaders", "YL57xq9U"],
  5: ["FerriteCore", "uXXizFIs"],
  6: ["ModernFix", "nmDcB62a"],
  7: ["Mod Menu", "mOgUt4GM"],
  8: ["Entity Culling", null],
  9: ["ImmediatelyFast", null],
  10: ["More Culling", null],
  11: ["Dynamic FPS", null],
  12: ["Krypton", null],
  13: ["Cloth Config API", null],
  14: ["YetAnotherConfigLib", null],
  15: ["Continuity", null],
  16: ["Zoomify", null],
  17: ["Puzzle", null],
  18: ["BetterGrassify", null],
  19: ["Debugify", null],
  20: ["LambDynamicLights", null],
  21: ["Paginated Advancements", null],
  22: ["Remove Reloading Screen", null],
  23: ["Fabric Language Kotlin", null],
  24: ["Reese's Sodium Options", null],
  25: ["Indium", null],
  26: ["CIT Resewn", null],
  27: ["Animatica", null],
  28: ["Capes", null],
  29: ["Chat Heads", null],
  30: ["Language Reload", null],
  31: ["No Chat Reports", null],
  32: ["Model Gap Fix", null],
  33: ["Not Enough Crashes", null],
  34: ["Fast IP Ping", null],
  35: ["Dark Loading Screen", null],
  36: ["Cull Less Leaves", null],
  37: ["Entity Model Features", null],
  38: ["Entity Texture Features", null],
  39: ["FabricSkyBoxes", null],
  40: ["Searchables", null],
  41: ["Enhanced Block Entities", "OVuFYfre"],
  42: ["Sodium Extra", "PtjYWJkn"],
};

/** 6.5.1 起覆盖文件里自带的那个 jar 的编号：不在平台上，没有工程。 */
const BUNDLED_JAR = 43;

function pad(n: number): string {
  return String(n).padStart(3, "0");
}

export function mockPackModPath(n: number): string {
  return `mods/${FO_SLUG}-mod-${pad(n)}.jar`;
}

function platformMod(n: number, rev: string): MockSyncFile {
  const entry = MOD_TITLES[n];
  if (entry === undefined) throw new Error(`夹具里没有第 ${n} 个 Mod 的名字`);
  const path = mockPackModPath(n);
  return { path, size: MOD_SIZE, hash: `${path}#${rev}`, provenance: "platform", project_id: entry[1] === null ? `fo-mod-${pad(n)}` : entry[1], title: entry[0] };
}

function bundledJar(rev: string): MockSyncFile {
  const path = mockPackModPath(BUNDLED_JAR);
  return { path, size: MOD_SIZE, hash: `${path}#${rev}`, provenance: "bundled", project_id: null, title: null };
}

/** 这些编号的 Mod，revs 里列了的用那一修订，其余用 base。 */
function mods(numbers: readonly number[], base: string, revs: Readonly<Record<number, string>> = {}): MockSyncFile[] {
  return numbers.map((n) => platformMod(n, revs[n] === undefined ? base : revs[n]));
}

function range(from: number, to: number): number[] {
  return Array.from({ length: to - from + 1 }, (_, i) => from + i);
}

const CONFIG_PATHS = {
  defaults: "config/fabulously-optimized/defaults.json",
  yosbr: "config/yosbr/options.txt",
  sodium: "config/sodium-options.json",
  iris: "config/iris.properties",
} as const;

/** 覆盖层里的四份配置，各自的修订。 */
function configs(revs: Readonly<Record<keyof typeof CONFIG_PATHS, string>>): MockSyncFile[] {
  return (Object.keys(CONFIG_PATHS) as (keyof typeof CONFIG_PATHS)[]).map((key) => {
    const path = CONFIG_PATHS[key];
    return { path, size: CONFIG_SIZE, hash: `${path}#${revs[key]}`, provenance: "bundled", project_id: null, title: null };
  });
}

/** 同一输入得同一串 length 位小写十六进制（FNV-1a 逐轮拼接），给夹具造 sha512 这类定长值。 */
export function mockStableHex(text: string, length: number): string {
  let out = "";
  for (let round = 0; out.length < length; round++) {
    let hash = 0x811c9dc5;
    for (const ch of `${round}:${text}`) {
      hash ^= ch.codePointAt(0) as number;
      hash = Math.imul(hash, 0x01000193) >>> 0;
    }
    out += hash.toString(16).padStart(8, "0");
  }
  return out.slice(0, length);
}

interface Spec {
  id: string;
  number: string;
  date: string;
  minecraft: string;
  loaderVersion: string;
  channel?: ModpackVersionBriefDto["release_channel"];
  packBytes: number;
  files: MockSyncFile[];
}

function build(spec: Spec): MockSyncVersion {
  const loaders: ModLoader[] = ["fabric"];
  return {
    brief: {
      version_id: spec.id,
      version_number: spec.number,
      name: `${FO_TITLE} ${spec.number}`,
      release_channel: spec.channel === undefined ? "release" : spec.channel,
      date_published: spec.date,
      game_versions: [spec.minecraft],
      loaders,
    },
    status: "listed",
    minecraft: spec.minecraft,
    loader: { kind: "fabric", version: spec.loaderVersion },
    packBytes: spec.packBytes,
    sha512: mockStableHex(`pack:${spec.id}`, 128),
    files: spec.files,
  };
}

/** 目录里已有的那一版：版本号、时刻、游戏版本、加载器、包大小与 Mod 数都照目录。 */
function fromCatalog(versionId: string, rev: string, configRevs: Readonly<Record<keyof typeof CONFIG_PATHS, string>>): MockSyncVersion {
  const found = findMockVersion("modrinth", FO_PROJECT_ID, versionId);
  if (found === undefined || found.manifest === null) throw new Error(`目录里没有 ${FO_TITLE} 的版本 ${versionId}`);
  const { info, manifest } = found;
  const minecraft = info.game_versions[0];
  if (minecraft === undefined || manifest.loader === null || info.file_size === null) throw new Error(`目录里 ${FO_TITLE} ${versionId} 的事实不全`);
  return build({
    id: versionId,
    number: info.version_number,
    date: info.date_published,
    minecraft,
    loaderVersion: manifest.loader.version,
    packBytes: info.file_size,
    files: [...mods(range(1, manifest.modFiles), rev), ...configs(configRevs)],
  });
}

function seed(): MockSyncVersion[] {
  const base = { defaults: "a", yosbr: "a", sodium: "a", iris: "a" };
  const v650 = { defaults: "650", yosbr: "650", sodium: "650", iris: "a" };
  const line650 = [...range(1, 40), 42];
  return [
    build({
      id: "fo-630",
      number: "6.3.0",
      date: "2026-09-10T00:00:00Z",
      minecraft: "1.21.1",
      loaderVersion: "0.16.7",
      packBytes: 2_380_800,
      files: [...mods([...range(1, 39), 41], "a", { 4: "630", 5: "630" }), ...configs({ ...base, defaults: "630" })],
    }),
    fromCatalog("fo-641", "a", { ...base, defaults: "641" }),
    build({
      id: "fo-650",
      number: "6.5.0",
      date: "2026-11-20T00:00:00Z",
      minecraft: "1.21.1",
      loaderVersion: "0.16.10",
      packBytes: 2_458_624,
      files: [...mods(line650, "a", { 1: "650", 2: "650", 3: "650" }), ...configs(v650)],
    }),
    build({
      id: "fo-651",
      number: "6.5.1",
      date: "2026-11-24T00:00:00Z",
      minecraft: "1.21.1",
      loaderVersion: "0.16.10",
      packBytes: 2_461_696,
      files: [...mods(line650, "a", { 1: "650", 2: "650", 3: "650" }), bundledJar("651"), ...configs({ ...v650, defaults: "651" })],
    }),
    build({
      id: "fo-660-beta",
      number: "6.6.0-beta.1",
      date: "2026-11-28T00:00:00Z",
      minecraft: "1.21.1",
      loaderVersion: "0.16.10",
      channel: "beta",
      packBytes: 2_469_888,
      files: [...mods(line650, "a", { 1: "650", 2: "650", 3: "650", 4: "660" }), bundledJar("651"), ...configs({ ...v650, defaults: "660" })],
    }),
    build({
      id: "fo-700",
      number: "7.0.0",
      date: "2026-11-25T00:00:00Z",
      minecraft: "1.21.4",
      loaderVersion: "0.16.14",
      packBytes: 2_519_040,
      files: [...mods(line650, "700"), ...configs({ defaults: "700", yosbr: "700", sodium: "700", iris: "700" })],
    }),
    fromCatalog("fo-5120", "5120", { defaults: "5120", yosbr: "5120", sodium: "5120", iris: "5120" }),
  ];
}

const VERSIONS: readonly MockSyncVersion[] = seed();

/** 工程的整张版本表（含收起的），顺序不代表新旧；不在夹具里的工程为 undefined（平台那边是 404）。 */
export function mockSyncVersions(projectId: string): readonly MockSyncVersion[] | undefined {
  return projectId === FO_PROJECT_ID ? VERSIONS : undefined;
}

export function findMockSyncVersion(projectId: string, versionId: string): MockSyncVersion | undefined {
  const versions = mockSyncVersions(projectId);
  return versions === undefined ? undefined : versions.find((v) => v.brief.version_id === versionId);
}
