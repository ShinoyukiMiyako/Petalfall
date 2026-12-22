// 新建实例流程文案的英文译表，与 copy.zh-CN.ts 同形。

import { LOADER_NAME } from "../../copy/common";
import { SETTINGS_SECTION_LABEL } from "../../copy/common.en-US";
import { formatBytes, formatRelative, formatRelativeLabel } from "../../domain/format";
import type { LoaderKind } from "../../domain/types";
import type { Copy } from "../../lib/i18n";
import type * as zh from "./copy.zh-CN";

export const STEP_LABEL = {
  name: "Name",
  version: "Game version",
  loader: "Loader",
  loaderVersion: "Loader version",
  cover: "Appearance",
  confirm: "Review",
} satisfies Copy<typeof zh.STEP_LABEL>;

export const RELEASE_TYPE_LABEL = {
  release: "Release",
  snapshot: "Snapshot",
  old: "Old",
} satisfies Copy<typeof zh.RELEASE_TYPE_LABEL>;

/** 卡片上限两行，窄，别写长。 */
export const LOADER_DESCRIPTION = {
  vanilla: "No loader, just the original game",
  fabric: "Light, quick on new versions, most performance mods",
  quilt: "A Fabric fork that runs most Fabric mods",
  forge: "The oldest, best for old versions and big modpacks",
  neoforge: "Forge's successor, home to big mods on new versions",
} satisfies Copy<typeof zh.LOADER_DESCRIPTION>;

const LIST = new Intl.ListFormat("en-US", { type: "conjunction" });

/** 「A」「A and B」「A, B, and C」。 */
const listNames = (names: readonly string[]) => LIST.format(names);
const listLoaders = (loaders: readonly LoaderKind[]) => listNames(loaders.map((k) => LOADER_NAME[k]));

export const CREATE_COPY = {
  importLocal: "Import local modpack…",
  subscribe: "Subscribe via link…",
  importLauncher: "Import from launcher…",
  pickFailed: "Couldn't open the file picker",
  title: "New instance",
  subtitle: (index, total, step) => `Step ${index} of ${total} · ${STEP_LABEL[step]}`,
  stepsLabel: "New instance steps",
  untitled: "Untitled instance",
  skippedValue: "Not needed for Vanilla",
  previewMeta: (mcVersion, loader, loaderVersion) =>
    loaderVersion === null ? `${mcVersion} · ${LOADER_NAME[loader]}` : `${mcVersion} · ${LOADER_NAME[loader]} ${loaderVersion}`,

  hintEnter: "Press",
  hintEnterAfter: "to continue",
  hintEsc: "Esc closes this at any time without saving your entries",
  cancel: "Cancel",
  back: "Back",
  next: "Next",
  create: "Create and install",
  creating: "Creating…",

  name: {
    title: "Name the instance",
    body: "Shown in the sidebar and the Library, and used as the name of the instance folder.",
    label: "Instance name",
    placeholder: "e.g. Weekend Survival",
    hint: "You can rename it at any time from the instance details",
    ideasLabel: "Suggestions",
    ideas: ["Survival", "Creative", "Friends", "Modded", "Skyblock"],
    roadmap: "Next, choose a game version, a loader, and a cover. You can jump back to any completed step on the left.",
  },

  version: {
    title: "Choose a game version",
    body: "Releases are the most stable. Snapshots are early previews of the next version and may damage worlds.",
    search: "Search versions",
    // 筛选行不折行，两个复选框只写名词
    snapshots: "Snapshots",
    old: "Old versions",
    count: (n) => `${n} ${n === 1 ? "version" : "versions"}`,
    stale: (since, now) => `Offline, showing the version list cached ${formatRelative(since, now)}`,
    latest: "Latest",
    // 选中的行把这两段并成一行，右边还有四个加载器标签，写全会被截断
    released: (at, now) => formatRelativeLabel(at, now),
    java: (major) => `Needs Java ${major}`,
    onlyVanilla: "Vanilla only",
    supports: (loaders) => `Supports ${listLoaders(loaders)}`,
    listLabel: "Game versions",
    noMatch: (query) => `No versions match “${query}”`,
    loadError: "Couldn't load the version list",
    loadingLabel: "Loading the version list",
    slowLoadingLabel: "Loading the version list. It's taking longer than usual…",
  },

  loader: {
    title: "Choose a loader",
    body: (mcVersion, count) => `${mcVersion} has ${count} ${count === 1 ? "option" : "options"}. To install mods, choose a loader. To play the original game only, choose Vanilla.`,
    listLabel: "Loaders",
    missing: (mcVersion, loaders) =>
      `${listLoaders(loaders)} ${loaders.length === 1 ? "isn't" : "aren't"} available for ${mcVersion} yet. To use ${loaders.length === 1 ? "it" : "them"}, choose a different game version.`,
    unavailable: (loader, message) => `Couldn't get ${LOADER_NAME[loader]} version info right now: ${message}`,
  },

  loaderVersion: {
    title: (loader) => `Choose a ${LOADER_NAME[loader]} version`,
    body: "The latest stable version is selected by default. If a mod isn't compatible with it, switch to an earlier version.",
    item: (loader, version) => `${LOADER_NAME[loader]} ${version}`,
    recommended: "Recommended",
    beta: "Beta",
    newest: "Latest release",
    betaNote: "Early access, may be unstable",
    older: "Earlier stable version",
    listLabel: (loader) => `${LOADER_NAME[loader]} versions`,
    loadError: (loader) => `Couldn't load the ${LOADER_NAME[loader]} version list`,
    empty: (loader, mcVersion) => `No ${LOADER_NAME[loader]} version for ${mcVersion} yet`,
    emptyBody: "Choose a different game version or loader.",
    loadingLabel: "Loading the loader versions",
  },

  cover: {
    title: "Choose a cover block",
    body: "For the instance card, sidebar icon, and large Home card.",
    shuffle: "Random block",
    listLabel: "Cover blocks",
  },

  confirm: {
    title: "Review and create",
    body: "Game files start downloading once you confirm. Progress is shown on the instance's sidebar icon and in Downloads.",
    name: "Name",
    version: "Game version",
    versionValue: (mcVersion, type) => `${mcVersion} · ${RELEASE_TYPE_LABEL[type]}`,
    loader: "Loader",
    vanilla: "Vanilla (no loader)",
    cover: "Cover",
    // Java 一行的值放不下时出省略号，写短
    java: "Java",
    javaInstalled: (major, vendor) => `Java ${major} · Installed (${vendor})`,
    javaAuto: (major) => `Needs Java ${major}, will be downloaded automatically`,
    javaManual: (major) => `Install Java ${major} before launch (automatic downloads are off)`,
    javaUnknown: (reason) => `Couldn't check which Java is needed: ${reason}`,
    javaPinnedMismatch: (pinned, required) => `Will use the default Java ${pinned}, but this version needs Java ${required}`,
    javaPinnedMissing: "The default Java set in Settings wasn't found",
    // 影响加对策两句连着放，横幅只有两行：写短
    pinnedLower: (pinned) => `The default Java ${pinned} is too old, so this instance will fail to launch.`,
    pinnedHigher: (pinned) => `The default Java ${pinned} is too new: old Forge versions and some mods will fail.`,
    pinnedGone: "The default Java wasn't found, so this instance will fail to launch.",
    pinnedFix: (required) => `After creating it, choose Java ${required} in its settings.`,
    pinnedFixDownload: (required) => `Download Java ${required} in Settings, then choose it for this instance.`,
    pinnedNote: (effect, fix) => `${effect} ${fix}`,
    download: "Download size",
    downloadValue: (bytes) => `About ${formatBytes(bytes)}`,
    downloadNoLoader: " · loader not included",
    downloadUnknown: "Can't be estimated",
    path: "Location",
    snapshotWarning: "Snapshots may have serious problems. Don't keep important worlds in this instance.",
    openAfter: "Open instance details afterwards",
    starter: {
      groupLabel: "Starter options",
      template: "Use default settings (key binds, render distance, server list)",
      templateFrom: (source, savedAt, now) =>
        source === null ? "From the default settings in the data folder" : savedAt === null ? `From “${source}”` : `From “${source}”, saved ${formatRelative(savedAt, now)}`,
      templateBlocked: {
        loading: "Loading default settings…",
        disabled: `Using default settings for new instances is off. You can turn it on in Settings > ${SETTINGS_SECTION_LABEL.game}.`,
        empty: "No default settings yet. You can save some from the settings of any instance.",
        shared: "This instance shares the settings in .minecraft with other instances that aren't isolated, so default settings can't be used.",
      },
      templateUnreadable: (message) => `Couldn't read the default settings: ${message}`,
      api: (name) => `Also install ${name}`,
      apiNote: (loader) => `Most ${LOADER_NAME[loader]} mods need it`,
      apiMissing: (name, mcVersion) => `No ${name} version for ${mcVersion} yet`,
      apiNotFound: (name) => `${name} wasn't found on Modrinth`,
      optifine: "Also install OptiFine",
      optifineNote: (label, asMod) => (asMod ? `Installs ${label} into the mods folder as a mod` : `Installs ${label}`),
      optifineNone: (mcVersion) => `No OptiFine release for ${mcVersion} yet`,
      optifineLoaderUnsupported: (mcVersion, loader) => `OptiFine for ${mcVersion} can't be installed with ${LOADER_NAME[loader]}`,
      optifineLoaderNewer: (loader, version) => `OptiFine doesn't support ${LOADER_NAME[loader]} ${version}. Choose a newer version in the “${STEP_LABEL.loaderVersion}” step.`,
      performance: (names) =>
        names.length === 0
          ? "Install performance mods"
          : names.length <= 2
            ? `Install performance mods (${listNames(names)})`
            : `Install performance mods (${names.slice(0, 2).join(", ")}, and ${names.length - 2} more)`,
      names: (names) => names.join(", "),
      missingVersion: (names, mcVersion) => `${listNames(names)} ${names.length === 1 ? "isn't" : "aren't"} available for ${mcVersion} yet and won't be installed`,
      missingProject: (names) => `${listNames(names)} ${names.length === 1 ? "wasn't" : "weren't"} found on Modrinth and won't be installed`,
      noneAvailable: (mcVersion) => `None of these mods are available for ${mcVersion} yet`,
      loading: "Checking which versions can be installed…",
      loadError: (message) => `Couldn't check which versions can be installed: ${message}`,
      footnote: "Selected mods are downloaded after the instance is installed and appear as a single row in Downloads. If they can't be installed, the instance itself isn't affected.",
    },
    autoPin: "The new instance will be pinned to the sidebar automatically",
    pinFull: "The sidebar already has 5 pinned instances, so this one won't be pinned automatically",
    failed: "Couldn't create the instance",
  },

  started: (name) => `Started installing “${name}”`,
  startedBody: "Progress is shown on the sidebar icon and in Downloads",

  discard: {
    title: "Discard the new instance?",
    body: "What you've entered won't be kept.",
    confirm: "Discard",
    cancel: "Keep editing",
  },

  retry: "Retry",
} satisfies Copy<typeof zh.CREATE_COPY>;
