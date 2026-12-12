// 实例卡面自定义文案的英文译表。

import { formatBytes } from "../domain/format";
import type { Copy } from "../lib/i18n";
import { SETTINGS_SECTION_LABEL } from "./common.en-US";
import type * as zh from "./cover.zh-CN";

const IMAGE_BODY =
  "PNG, JPEG, and WebP files up to 20 MB. The image is cropped to a centered square, scaled to 16 × 16, and shown on all three faces. It's saved in this instance only and isn't included in exported modpacks.";

export const BLOCK_PICKER_COPY = {
  title: "Choose a cover block",
  tabsLabel: "Block categories",
  // 七个页签一行放得下才不用横向滚动，名称都取短的
  tab: {
    recommended: "Picks",
    building: "Building",
    colored: "Colored",
    natural: "Natural",
    functional: "Functional",
    search: "Search",
    image: "Image",
  },
  gridLabel: {
    recommended: "Recommended blocks",
    building: "Building blocks",
    colored: "Colored blocks",
    natural: "Natural blocks",
    functional: "Functional blocks",
    search: "Search results",
  },
  searchLabel: "Search blocks",
  searchPlaceholder: "Search by English name, Chinese name, or ID",
  noMatch: (query: string) => `No results for “${query}”`,
  noMatchBody: "Try another keyword. You can search by English name, Chinese name, or block ID",
  image: {
    title: "Use a custom image as the block",
    currentTitle: "Using a custom image",
    body: IMAGE_BODY,
    currentBody: `Choose a block on another tab to switch back to block textures. ${IMAGE_BODY}`,
    pick: "Choose image",
    replace: "Change image",
  },
} satisfies Copy<typeof zh.BLOCK_PICKER_COPY>;

const SOURCE_AND_SIZE =
  `Textures are downloaded from Mojang's official source or a mirror, following the file download source in Settings > ${SETTINGS_SECTION_LABEL.download}. The full download is about 20 to 40 MB. Afterwards, only the block-related files are kept, which take up less than 1 MB.`;

export const ART_DOWNLOAD_COPY = {
  title: "No vanilla textures on this computer",
  body: `Once they're downloaded, you can choose from all full blocks. ${SOURCE_AND_SIZE}`,
  degradedTitle: "Vanilla textures on this computer are incomplete",
  degradedBody: `The newest vanilla version on this computer is older than 1.20. Some of the blocks under “Picks” weren't in the game yet, so they can only be shown as the instance emblem. Download the textures of the latest release to fill them in. ${SOURCE_AND_SIZE}`,
  compactBody: "Download vanilla textures from Mojang's official source or a mirror. The full download is about 20 to 40 MB, and less than 1 MB is kept afterwards.",
  skinNote: "No vanilla textures on this computer, so default skins can't be shown. The full download is about 20 to 40 MB, and less than 1 MB is kept afterwards.",
  skinNoteShort: "No vanilla textures on this computer, so default skins can't be shown.",
  offlineReason: "Connect to the internet to download",
  download: "Download vanilla textures",
  retry: "Retry",
  failedNote: "The last download didn't finish",
  catalogFailedNote: "Downloaded, but couldn't be loaded",
  failed: "Couldn't download vanilla textures",
  starting: "Preparing to download",
  stage: {
    manifest: "Checking the version list",
    client: "Downloading the client",
    names: "Downloading Chinese names",
    extract: "Extracting block textures",
  },
  bytes: (downloaded: number, total: number | null) =>
    total === null ? `Downloaded ${formatBytes(downloaded)}` : `Downloaded ${formatBytes(downloaded)} of ${formatBytes(total)}`,
  finishing: "Loading textures…",
  progressLabel: "Vanilla texture download progress",
} satisfies Copy<typeof zh.ART_DOWNLOAD_COPY>;
