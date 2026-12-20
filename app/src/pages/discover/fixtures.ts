// 发现页测试用的样本构造：只被本目录的 *.test.ts(x) 引用。

import type { InstanceSummary } from "../../domain/adapt";
import type { InstanceMatch, InstanceMatchWire, ModVersionInfo, SearchEntry, SearchResultDto } from "../../state/queries/discover";

export function summary(id: string, overrides: Partial<InstanceSummary> = {}): InstanceSummary {
  return {
    id,
    name: id,
    mcVersion: "1.21.1",
    loader: "fabric",
    loaderVersion: "0.16.5",
    extraLoaders: [],
    releaseType: "release",
    javaMajor: 21,
    quickPlay: { singleplayer: true, multiplayer: true },
    description: null,
    cover: null,
    coverImage: null,
    coverImageHue: null,
    background: "follow",
    backgroundImage: null,
    pinned: false,
    status: "ready",
    brokenReason: null,
    unrepairableReason: null,
    unrepairableKind: null,
    renameTo: null,
    createdAt: 1_700_000_000_000,
    lastPlayedAt: null,
    playtimeMin: 0,
    playError: null,
    dirError: null,
    modCount: 0,
    worldCount: 0,
    resourcePackCount: 0,
    isolated: false,
    nameOnJavaPath: true,
    memoryMb: null,
    isolationSetting: "follow_global",
    modpack: null,
    modpackError: null,
    lastCrashAt: null,
    lastCrashError: null,
    activity: null,
    usedBy: null,
    baseBusy: null,
    settingsError: null,
    incomplete: null,
    placeholder: false,
    ...overrides,
  };
}

export function modVersion(id: string, overrides: Partial<ModVersionInfo> = {}): ModVersionInfo {
  return {
    version_id: id,
    project_id: "P1",
    platform: "modrinth",
    name: `版本 ${id}`,
    version_number: id,
    release_channel: "release",
    game_versions: ["1.21.1"],
    loaders: ["fabric"],
    file_name: `${id}.jar`,
    file_size: 1024,
    sha1: null,
    download_url: null,
    date_published: "2026-10-01T00:00:00Z",
    dependencies: [],
    ...overrides,
  };
}

/** 落位矩阵的一行：直接测判定时原因是写好的句子，模拟后端返回时是种类与参数。 */
export function match(instanceId: string, overrides?: Partial<InstanceMatch>): InstanceMatch;
export function match(instanceId: string, overrides: Partial<InstanceMatchWire>): InstanceMatchWire;
export function match(instanceId: string, overrides: Partial<InstanceMatch | InstanceMatchWire> = {}): InstanceMatch | InstanceMatchWire {
  return {
    version_id: instanceId,
    mc_version: "1.21.1",
    loaders: ["fabric"],
    state: "compatible",
    compatibility: { kind: "match" },
    best_version: modVersion("v2"),
    installed: null,
    world_copies: null,
    shader_loader: null,
    bridge: null,
    ...overrides,
  };
}

export function entry(projectId: string, overrides: Partial<SearchEntry> = {}): SearchEntry {
  return {
    platform: "modrinth",
    project_id: projectId,
    slug: projectId.toLowerCase(),
    title: `资源 ${projectId}`,
    description: `${projectId} 的简介`,
    author: "作者",
    downloads: 1000,
    follows: 10,
    icon_url: null,
    gallery_url: null,
    hue: 200,
    categories: [],
    loaders: ["fabric"],
    resource_type: "mod",
    date_modified: "2026-10-01T00:00:00Z",
    page_url: null,
    sources: [],
    zh_name: null,
    ...overrides,
  };
}

export function result(hits: SearchEntry[], overrides: Partial<SearchResultDto> = {}): SearchResultDto {
  return { hits, total: hits.length, errors: [], skipped: [], next_cursor: null, zh_query: null, ...overrides };
}
