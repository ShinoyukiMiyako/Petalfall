// 各处共用的基础文案的英文译表。

import { APP_NAME_EN } from "../lib/app-info";
import type { Copy } from "../lib/i18n";
import type * as zh from "./common.zh-CN";

export const BOOT_FAILURE_COPY = {
  unsupported: {
    title: "WebView2 Runtime update required",
    body: `The installed Microsoft Edge WebView2 Runtime is too old and lacks styling features the interface needs. Please update it, then reopen ${APP_NAME_EN}.`,
    missing: (features: readonly string[]) => `WebView2 Runtime doesn't support ${features.join(", ")}`,
  },
  failed: {
    title: `${APP_NAME_EN} couldn't start`,
    body: "Startup failed. The error details are below. If this keeps happening, include them when you report the problem.",
  },
} satisfies Copy<typeof zh.BOOT_FAILURE_COPY>;

export const SLOW_LOADING_HINT = "Taking longer than usual. Still loading…" satisfies Copy<typeof zh.SLOW_LOADING_HINT>;

export const ERROR_SCREEN_ACTIONS = {
  reload: "Reload",
  copy: "Copy error details",
  copied: "Copied",
} satisfies Copy<typeof zh.ERROR_SCREEN_ACTIONS>;

export const PAGE_LABEL = {
  home: "Home",
  library: "Library",
  instance: "Instance",
  discover: "Discover",
  resources: "Resources",
  tasks: "Downloads",
  accounts: "Accounts",
  settings: "Settings",
} satisfies Copy<typeof zh.PAGE_LABEL>;

export const INSTANCE_TAB_LABEL = {
  overview: "Overview",
  mods: "Mods",
  resources: "Resources",
  settings: "Settings",
  logs: "Logs and history",
  crash: "Crash diagnosis",
  extensions: "Extensions",
} satisfies Copy<typeof zh.INSTANCE_TAB_LABEL>;

export const SETTINGS_SECTION_LABEL = {
  general: "General",
  download: "Downloads",
  java: "Java",
  game: "Game",
  storage: "Storage",
  appearance: "Appearance",
  about: "About",
  plugins: "Plugins",
} satisfies Copy<typeof zh.SETTINGS_SECTION_LABEL>;

export const RELEASE_CHANNEL_LABEL = {
  stable: "Stable",
  beta: "Beta",
  preview: "Preview",
} satisfies Copy<typeof zh.RELEASE_CHANNEL_LABEL>;

export const VANILLA_NAME = "Vanilla" satisfies Copy<typeof zh.VANILLA_NAME>;

export const OFFICIAL_LAUNCHER_NAME = "Minecraft Launcher" satisfies Copy<typeof zh.OFFICIAL_LAUNCHER_NAME>;

export const UNKNOWN_MOD_VERSION = "unknown version" satisfies Copy<typeof zh.UNKNOWN_MOD_VERSION>;

export const FOREIGN_SETTING_FIELD_LABEL = {
  isolation: "Version isolation",
  memory_mb: "Maximum memory",
  java: "Java",
  jvm_args: "JVM arguments",
  resolution: "Window resolution",
  fullscreen: "Full screen",
  description: "Description",
} satisfies Copy<typeof zh.FOREIGN_SETTING_FIELD_LABEL>;

export const COVER_LABEL = {
  cherry_planks: "Cherry Planks",
  cherry_leaves: "Cherry Leaves",
  grass_block: "Grass Block",
  moss_block: "Moss Block",
  honeycomb_block: "Honeycomb Block",
  amethyst_block: "Block of Amethyst",
  copper_block: "Block of Copper",
  prismarine_bricks: "Prismarine Bricks",
  deepslate_tiles: "Deepslate Tiles",
  purpur_block: "Purpur Block",
  mossy_cobblestone: "Mossy Cobblestone",
  red_wool: "Red Wool",
  blue_ice: "Blue Ice",
  oxidized_copper: "Oxidized Copper",
  netherrack: "Netherrack",
  end_stone_bricks: "End Stone Bricks",
} satisfies Copy<typeof zh.COVER_LABEL>;

export const INSTANCE_NAME_ERROR = {
  empty: "Enter an instance name",
  too_long: "Names can have up to 32 characters",
  illegal_char: 'Names can\'t contain any of these characters: \\ / : * ? " < > |',
  reserved: "Windows doesn't allow this as a folder name",
  leading_dot: "Names can't start with a period",
  duplicate: "An instance with this name already exists. Use another name",
} satisfies Copy<typeof zh.INSTANCE_NAME_ERROR>;

export const INSTANCE_NAME_UNREADABLE = {
  error: (char: string) => `Java can't read “${char}” on this computer. Use a different character`,
  note: (char: string) => `Java can't read “${char}”. The instance won't launch if version isolation is turned on`,
  unsure: (char: string) => `Java can't read “${char}”. The instance may not launch`,
} satisfies Copy<typeof zh.INSTANCE_NAME_UNREADABLE>;

export const OFFLINE_NAME_COPY = {
  hint: "3 to 16 English letters, digits, or underscores recommended. Servers show this name when you join",
  empty: "Enter a username",
  tooLong: "Up to 16 characters",
  quote: "Can't contain double quotes",
  duplicate: "An account with this name already exists",
  spaceOrNonAscii: "Has spaces or non-ASCII characters. Minecraft 1.20.2 and 1.20.3 can't open worlds or join servers with this name",
  nonStandard: "Has symbols other than English letters, digits, and underscores. Some servers may not accept it",
  tooShort: "Fewer than 3 characters. Most servers will reject it",
  ok: "Valid username",
  submit: "Add and use",
} satisfies Copy<typeof zh.OFFLINE_NAME_COPY>;

export const REINSTALL_LOADER_LABEL = "Reinstall loader" satisfies Copy<typeof zh.REINSTALL_LOADER_LABEL>;
export const LOADER_LIBRARY_MISSING_REASON =
  "Files that come with the loader are missing or damaged. Only the loader's own installer can create them, so the loader needs to be reinstalled" satisfies Copy<
    typeof zh.LOADER_LIBRARY_MISSING_REASON
  >;
