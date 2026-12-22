import { useState, type RefObject } from "react";
import type { InstanceSummary } from "../../../domain/adapt";
import { useRunner } from "../../../shell/useRunner";
import { useShell } from "../../../shell/shell";
import {
  createPublisherKey,
  importPublisherBackup,
  pickBackupKeyFile,
  rotatePublisherKey,
  type PublishPreviewDto,
  type PublisherDto,
} from "../../../state/queries/pack-publish";
import type { ResourceResult } from "../../../state/resource";
import { usePickFolder } from "../../discover/platform";
import { PUBLISH_COPY } from "../publish-copy";
import { buildPublishOptions, friendlyErrorMessage, validatePackId, type PublishDraft } from "./draft";
import type { FirstKeyMode, ManageKeyPanel } from "./PublishKeyAndOutputStep";

interface PublisherKeysOptions {
  inst: InstanceSummary;
  preview: ResourceResult<PublishPreviewDto>;
  draft: PublishDraft | null;
  setDraft(next: PublishDraft): void;
  gameDir: string | null;
  mountedRef: RefObject<boolean>;
}

// 切回配置时保留密钥与输出选项，口令随弹窗关闭清空。
export function usePublisherKeys({
  inst,
  preview,
  draft,
  setDraft,
  gameDir,
  mountedRef,
}: PublisherKeysOptions) {
  const { saveFile } = useShell();
  const run = useRunner();
  const pickFolder = usePickFolder();
  const [publisher, setPublisher] = useState<PublisherDto | null>(null);
  const [publisherSynced, setPublisherSynced] = useState(false);

  // 密钥子流程状态：口令仅保存在组件内存，操作完成或关闭时清空
  const [firstKeyMode, setFirstKeyMode] = useState<FirstKeyMode>("create");
  const [managePanel, setManagePanel] = useState<ManageKeyPanel>("none");
  const [createPassphrase, setCreatePassphrase] = useState("");
  const [createPassphraseConfirm, setCreatePassphraseConfirm] = useState("");
  const [createBackupPath, setCreateBackupPath] = useState("");
  const [importPath, setImportPath] = useState("");
  const [importPassphrase, setImportPassphrase] = useState("");
  const [importLink, setImportLink] = useState("");
  const [rotateOldPath, setRotateOldPath] = useState("");
  const [rotatePassphrase, setRotatePassphrase] = useState("");
  const [rotateNewPath, setRotateNewPath] = useState("");
  const [keyBusy, setKeyBusy] = useState(false);
  const [keyNotice, setKeyNotice] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);

  // 发布输出与签名口令
  const [destination, setDestination] = useState("");
  const [signPassphrase, setSignPassphrase] = useState("");

  if (!publisherSynced && preview.status === "ready") {
    setPublisher(preview.data.publisher);
    setPublisherSynced(true);
  }

  const chooseSaveBackupPath = async (setter: (path: string) => void) => {
    const packSlug = draft !== null && draft.packId.trim() !== "" ? draft.packId.trim() : "server-pack";
    const picked = await run(
      () =>
        saveFile(
          {
            title: PUBLISH_COPY.key.saveDialogTitle,
            filter: { name: PUBLISH_COPY.key.saveDialogFilter, extensions: ["petalfall-keys"] },
          },
          `${packSlug}.petalfall-keys`,
        ),
      PUBLISH_COPY.errors.pickFileFailed,
    );
    if (picked.ok && picked.value !== null) setter(picked.value);
  };

  const chooseExistingBackupPath = async (setter: (path: string) => void) => {
    const picked = await run(
      () => pickBackupKeyFile(PUBLISH_COPY.key.pickDialogTitle, PUBLISH_COPY.key.pickDialogFilter),
      PUBLISH_COPY.errors.pickFileFailed,
    );
    if (picked.ok && picked.value !== null) setter(picked.value);
  };

  const chooseDestinationFolder = async () => {
    const picked = await run(() => pickFolder(gameDir ?? "", PUBLISH_COPY.output.pickFolderTitle), PUBLISH_COPY.errors.pickFolderFailed);
    if (picked.ok && picked.value !== null) setDestination(picked.value);
  };

  const createKeyReason =
    draft === null
      ? PUBLISH_COPY.readingReason
      : validatePackId(draft.packId) !== null
        ? (validatePackId(draft.packId) ?? undefined)
        : createPassphrase === ""
          ? PUBLISH_COPY.validation.needCreatePassphrase
          : createPassphrase !== createPassphraseConfirm
            ? PUBLISH_COPY.key.passphraseMismatch
            : createBackupPath.trim() === ""
              ? PUBLISH_COPY.validation.needBackupPath
              : undefined;

  const handleCreateKey = async () => {
    if (preview.status !== "ready" || draft === null || createKeyReason !== undefined || keyBusy) return;
    setKeyBusy(true);
    setActionError(null);
    setKeyNotice(null);
    try {
      const created = await createPublisherKey(inst.id, buildPublishOptions(draft, preview.data), createPassphrase, createBackupPath.trim());
      if (!mountedRef.current) return;
      setPublisher(created);
      setCreatePassphrase("");
      setCreatePassphraseConfirm("");
      setKeyNotice(PUBLISH_COPY.key.createdNotice);
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(PUBLISH_COPY.errors.createKeyFailed(friendlyErrorMessage(error)));
    } finally {
      if (mountedRef.current) setKeyBusy(false);
    }
  };

  const importKeyReason =
    importPath.trim() === ""
      ? PUBLISH_COPY.validation.needImportPath
      : importPassphrase === ""
        ? PUBLISH_COPY.validation.needPassphrase
        : importLink.trim() === ""
          ? PUBLISH_COPY.validation.needImportLink
          : undefined;

  const handleImportBackup = async () => {
    if (preview.status !== "ready" || draft === null || importKeyReason !== undefined || keyBusy) return;
    setKeyBusy(true);
    setActionError(null);
    setKeyNotice(null);
    try {
      const imported = await importPublisherBackup(
        inst.id,
        buildPublishOptions(draft, preview.data),
        importPath.trim(),
        importPassphrase,
        importLink.trim(),
      );
      if (!mountedRef.current) return;
      setPublisher(imported);
      setDraft({
        ...draft,
        packId: imported.pack_id,
        manifestUrl: draft.manifestUrl.trim() === "" && imported.manifest_url !== null ? imported.manifest_url : draft.manifestUrl,
      });
      setImportPassphrase("");
      setManagePanel("none");
      setKeyNotice(PUBLISH_COPY.key.importedNotice);
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(PUBLISH_COPY.errors.importBackupFailed(friendlyErrorMessage(error)));
    } finally {
      if (mountedRef.current) setKeyBusy(false);
    }
  };

  const rotateKeyReason =
    publisher === null
      ? PUBLISH_COPY.validation.needBackupExport
      : rotateOldPath.trim() === ""
        ? PUBLISH_COPY.validation.needRotateOldPath
        : rotatePassphrase === ""
          ? PUBLISH_COPY.validation.needPassphrase
          : rotateNewPath.trim() === ""
            ? PUBLISH_COPY.validation.needRotateNewPath
            : undefined;

  const handleRotateKey = async () => {
    if (publisher === null || rotateKeyReason !== undefined || keyBusy) return;
    setKeyBusy(true);
    setActionError(null);
    setKeyNotice(null);
    try {
      const rotated = await rotatePublisherKey(publisher.pack_id, rotateOldPath.trim(), rotatePassphrase, rotateNewPath.trim());
      if (!mountedRef.current) return;
      setPublisher(rotated);
      setRotatePassphrase("");
      setManagePanel("none");
      setKeyNotice(PUBLISH_COPY.key.rotatedNotice(rotated.epoch));
    } catch (error) {
      if (!mountedRef.current) return;
      setActionError(PUBLISH_COPY.errors.rotateKeyFailed(friendlyErrorMessage(error)));
    } finally {
      if (mountedRef.current) setKeyBusy(false);
    }
  };

  const clearPassphrases = () => {
    setCreatePassphrase("");
    setCreatePassphraseConfirm("");
    setImportPassphrase("");
    setRotatePassphrase("");
    setSignPassphrase("");
  };

  const keyProps = {
    publisher,
    firstKeyMode,
    onFirstKeyMode: setFirstKeyMode,
    managePanel,
    onManagePanel: setManagePanel,
    createPassphrase,
    onCreatePassphrase: setCreatePassphrase,
    createPassphraseConfirm,
    onCreatePassphraseConfirm: setCreatePassphraseConfirm,
    createBackupPath,
    onCreateBackupPath: setCreateBackupPath,
    onPickCreateBackup: () => void chooseSaveBackupPath(setCreateBackupPath),
    createKeyReason,
    onCreateKey: () => void handleCreateKey(),
    importPath,
    onImportPath: setImportPath,
    onPickImportPath: () => void chooseExistingBackupPath(setImportPath),
    importPassphrase,
    onImportPassphrase: setImportPassphrase,
    importLink,
    onImportLink: setImportLink,
    importKeyReason,
    onImportBackup: () => void handleImportBackup(),
    rotateOldPath,
    onRotateOldPath: setRotateOldPath,
    onPickRotateOldPath: () => void chooseExistingBackupPath(setRotateOldPath),
    rotatePassphrase,
    onRotatePassphrase: setRotatePassphrase,
    rotateNewPath,
    onRotateNewPath: setRotateNewPath,
    onPickRotateNewPath: () => void chooseSaveBackupPath(setRotateNewPath),
    rotateKeyReason,
    onRotateKey: () => void handleRotateKey(),
    keyBusy,
    keyNotice,
    actionError,
    destination,
    onDestination: setDestination,
    onPickDestination: () => void chooseDestinationFolder(),
    signPassphrase,
    onSignPassphrase: setSignPassphrase,
  };

  return { keyProps, clearPassphrases, setSignPassphrase, setActionError };
}
