// 自托管签名整合包订阅确认页与重新订阅页文案的英文译表。
import { SETTINGS_SECTION_LABEL } from "../../../copy/common.en-US";
import { formatBytes, formatMemory } from "../../../domain/format";
import { APP_NAME_EN } from "../../../lib/app-info";
import type { Copy } from "../../../lib/i18n";
import { DOWNLOAD_COPY } from "../../settings/general-copy.en-US";
import type * as zh from "./copy.zh-CN";

const files = (count: number) => `${count} ${count === 1 ? "file" : "files"}`;

const release = (epoch: number, serial: number) => `Epoch ${epoch} · Release ${serial}`;

export const SUBSCRIBE_SIGNED_COPY = {
  title: "Subscribe to server modpack",
  resubscribeTitle: "Resubscribe with a new link",
  loadingPreview: "Getting and checking the modpack manifest…",
  previewFailedTitle: "Couldn't read the modpack manifest",
  retryPreview: "Retry",
  staleHint: "The modpack manifest was updated while you were confirming. Reload the preview and check it before subscribing.",
  reloadPreview: "Reload preview",
  cancel: "Cancel",
  docs: "View docs (Simplified Chinese)",
  docsFailed: "Couldn't open the documentation",
  backToInput: "Edit link",
  confirmSubscribe: "Subscribe",
  confirmResubscribe: "Resubscribe",
  resubscribing: "Changing subscription…",
  noGameDir: "The current game directory hasn't been read yet. Try again in a moment",
  trustWarning: "Once you subscribe, this server owner will be able to run any program on this computer from then on. Only subscribe to servers you trust.",
  ownerAuthoredNote: "The name, description, and release notes below are provided by the server owner",
  unencryptedWarning: "The connection isn't encrypted: the contents are protected by the signature, but others on the network can see which files are downloaded",
  platformUncheckedWarning: "Couldn't check the source of some files with Modrinth or CurseForge. Files that weren't checked are all listed as provided by the server owner.",
  restrictedConfirm: {
    title: "This modpack depends on a download setting",
    body: (count) => {
      const restricted = count === 1 ? "The author of 1 file in this modpack doesn't allow launchers to download it directly." : `The authors of ${count} files in this modpack don't allow launchers to download them directly.`;
      return `${restricted} To download ${count === 1 ? "it" : "them"}, “${DOWNLOAD_COPY.restricted}” must be turned on in Settings > ${SETTINGS_SECTION_LABEL.download}. That setting is currently off. Once it's on, ${APP_NAME_EN} will work out the address from the file ID and download directly. Turn it on and continue subscribing?`;
    },
    confirm: "Turn on and subscribe",
  },
  expiredWarning: (validUntil) =>
    validUntil === null
      ? "This modpack's manifest has expired. The server owner hasn't re-signed it in a long time."
      : `This modpack's manifest expired on ${validUntil}. The server owner hasn't re-signed it in a long time.`,
  homepagePrefix: "Web page provided by the server owner (shown for reference, never opened automatically): ",
  releaseMeta: (epoch, serial, version) => (version === null ? release(epoch, serial) : `${version} · ${release(epoch, serial)}`),
  signerSection: "Signer fingerprint",
  manifestUrlPrefix: "Manifest URL: ",
  hostsSection: "Hosts to be contacted",
  noExtraHosts: "Files are downloaded only from known platform hosts",
  hostRole: {
    manifest: "Manifest",
    files: "File downloads",
  },
  hostUnencryptedTag: "Not encrypted",
  hostLanTag: "LAN",
  environmentSection: "Game environment and recommended settings",
  gameAndLoader: (minecraft, loader) => `Game and loader: ${minecraft} · ${loader}`,
  recommendedMemory: (mb) => `Recommended maximum memory: ${formatMemory(mb)}`,
  recommendedJava: (major) => `Recommended Java: ${major} or later`,
  filesSection: "Files by source",
  platformFilesLabel: "From platforms",
  ownerFilesLabel: "Provided by the server owner",
  fileStats: (count, bytes) => `${files(count)} · ${formatBytes(bytes)}`,
  ownerJarsHeading: (count) => `.jar files provided by the server owner (${count})`,
  noOwnerJars: "No .jar files provided by the server owner",
  groupsSection: "Optional groups",
  groupMeta: (count, bytes) => `${files(count)} · ${formatBytes(bytes)}`,
  serversSection: "Pinned servers",
  serversHint: "When you first subscribe, selected servers will be pinned to Home and linked to this instance",
  modeSection: "Updates",
  modeAutoTitle: "Automatic",
  modeAutoDesc: "If a new version is found before launch, it's applied automatically. You'll be notified afterwards and can roll back to the previous version",
  modeAskTitle: "Ask first",
  modeAskDesc: "If a new version is found before launch, its changes are shown first, and it's applied only after you confirm",
  instanceNameSection: "New instance name",
  instanceNameHint: "Version isolation is always on for this instance, so it and existing instances don't affect each other",
  startedToast: (name) => `Subscribing to “${name}”`,
  startedBody: "See Downloads for progress",
  subscribeFailedTitle: "Couldn't subscribe",
  resubscribeFailedTitle: "Couldn't resubscribe",
  resubscribeInputDesc: "Paste the new self-hosted modpack link from the server owner (ending in #petalfall-key=…). Compare the old and new signers before confirming the change.",
  resubscribeInputLabel: "New subscription link",
  resubscribeInputPlaceholder: "https://example.org/manifest.json#petalfall-key=…",
  resubscribeEmptyError: "Enter a subscription link ending in #petalfall-key=…",
  resubscribeNotSignedError: "This link is missing the #petalfall-key= public key. Paste the full subscription link from the server owner",
  resubscribeNext: "Get new manifest",
  resubscribeFetching: "Getting manifest…",
  resubscribeKeepNote: "The instance folder, existing worlds, and file ownership records will all be kept. Only the subscription URL and the signer will change.",
  oldSignerLabel: "Original signer",
  newSignerLabel: "New signer",
  signerChangedTag: "Signer changed",
  signerSameTag: "Same signer",
} satisfies Copy<typeof zh.SUBSCRIBE_SIGNED_COPY>;
