import type { PublisherDto } from "../../../state/queries/pack-publish";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Field } from "../../../ui/Field";
import { Inset } from "../../../ui/Inset";
import { KV } from "../../../ui/KV";
import { SectionTitle } from "../../../ui/SectionTitle";
import { SegmentedControl } from "../../../ui/SegmentedControl";
import { TextInput } from "../../../ui/TextInput";
import { WarnNote } from "../../../ui/WarnNote";
import { PUBLISH_COPY } from "../publish-copy";
import styles from "../PublishPackModal.module.css";

export type FirstKeyMode = "create" | "import";
export type ManageKeyPanel = "none" | "import" | "rotate";

interface PublishKeyAndOutputStepProps {
  compact: boolean;
  publisher: PublisherDto | null;
  firstKeyMode: FirstKeyMode;
  onFirstKeyMode(mode: FirstKeyMode): void;
  managePanel: ManageKeyPanel;
  onManagePanel(panel: ManageKeyPanel): void;
  createPassphrase: string;
  onCreatePassphrase(v: string): void;
  createPassphraseConfirm: string;
  onCreatePassphraseConfirm(v: string): void;
  createBackupPath: string;
  onCreateBackupPath(v: string): void;
  onPickCreateBackup(): void;
  createKeyReason: string | undefined;
  onCreateKey(): void;
  importPath: string;
  onImportPath(v: string): void;
  onPickImportPath(): void;
  importPassphrase: string;
  onImportPassphrase(v: string): void;
  importLink: string;
  onImportLink(v: string): void;
  importKeyReason: string | undefined;
  onImportBackup(): void;
  rotateOldPath: string;
  onRotateOldPath(v: string): void;
  onPickRotateOldPath(): void;
  rotatePassphrase: string;
  onRotatePassphrase(v: string): void;
  rotateNewPath: string;
  onRotateNewPath(v: string): void;
  onPickRotateNewPath(): void;
  rotateKeyReason: string | undefined;
  onRotateKey(): void;
  keyBusy: boolean;
  keyNotice: string | null;
  actionError: string | null;
  destination: string;
  onDestination(v: string): void;
  onPickDestination(): void;
  signPassphrase: string;
  onSignPassphrase(v: string): void;
}

export function PublishKeyAndOutputStep(props: PublishKeyAndOutputStepProps) {
  const { publisher, compact } = props;
  const keyReady = publisher !== null && publisher.backup_exported;

  return (
    <div className={styles.body}>
      {props.actionError !== null && (
        <Callout tone="danger" announce fullText>
          {props.actionError}
        </Callout>
      )}
      {props.keyNotice !== null && (
        <Callout tone="ok" announce fullText>
          {props.keyNotice}
        </Callout>
      )}

      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.key.sectionTitle}</SectionTitle>

        {!keyReady ? (
          <>
            <Callout tone="warn" fullText>
              {PUBLISH_COPY.key.needBackupBanner}
            </Callout>

            <SegmentedControl<FirstKeyMode>
              value={props.firstKeyMode}
              onChange={props.onFirstKeyMode}
              size="md"
              ariaLabel={PUBLISH_COPY.key.sectionTitle}
              options={[
                { value: "create", label: PUBLISH_COPY.key.createTab, icon: "key" },
                { value: "import", label: PUBLISH_COPY.key.importTab, icon: "folder-open" },
              ]}
            />

            {props.firstKeyMode === "create" ? (
              <div className={styles.subPanel}>
                <div className={styles.grid2} data-compact={compact ? "" : undefined}>
                  <Field label={PUBLISH_COPY.key.passphraseLabel}>
                    <TextInput
                      type="password"
                      value={props.createPassphrase}
                      onChange={props.onCreatePassphrase}
                      placeholder={PUBLISH_COPY.key.passphrasePlaceholder}
                      autoComplete="new-password"
                      spellCheck={false}
                      data-autofocus=""
                    />
                  </Field>
                  <Field
                    label={PUBLISH_COPY.key.passphraseConfirmLabel}
                    error={
                      props.createPassphraseConfirm !== "" && props.createPassphrase !== props.createPassphraseConfirm
                        ? PUBLISH_COPY.key.passphraseMismatch
                        : undefined
                    }
                  >
                    <TextInput
                      type="password"
                      value={props.createPassphraseConfirm}
                      onChange={props.onCreatePassphraseConfirm}
                      placeholder={PUBLISH_COPY.key.passphraseConfirmPlaceholder}
                      autoComplete="new-password"
                      spellCheck={false}
                    />
                  </Field>
                </div>
                <p className={styles.hint}>{PUBLISH_COPY.key.passphraseSecurityNote}</p>

                <Field label={PUBLISH_COPY.key.backupSaveLabel}>
                  <div className={styles.pathRow}>
                    <TextInput
                      value={props.createBackupPath}
                      onChange={props.onCreateBackupPath}
                      placeholder={PUBLISH_COPY.key.backupSavePlaceholder}
                    />
                    <Button variant="secondary" size="md" icon="folder" onClick={props.onPickCreateBackup}>
                      {PUBLISH_COPY.key.chooseSavePath}
                    </Button>
                  </div>
                </Field>

                <div className={styles.inlineActions}>
                  <Button
                    variant="secondary"
                    icon="key"
                    loading={props.keyBusy}
                    disabledReason={props.createKeyReason}
                    onClick={props.onCreateKey}
                  >
                    {props.keyBusy ? PUBLISH_COPY.key.creatingAction : PUBLISH_COPY.key.createAction}
                  </Button>
                </div>
              </div>
            ) : (
              <ImportBackupPanel
                importPath={props.importPath}
                onImportPath={props.onImportPath}
                onPickImportPath={props.onPickImportPath}
                importPassphrase={props.importPassphrase}
                onImportPassphrase={props.onImportPassphrase}
                importLink={props.importLink}
                onImportLink={props.onImportLink}
                importKeyReason={props.importKeyReason}
                keyBusy={props.keyBusy}
                onImportBackup={props.onImportBackup}
              />
            )}
          </>
        ) : (
          <>
            <Inset as="section">
              <KV
                rows={[
                  { label: PUBLISH_COPY.key.readyFingerprint, value: <span className={styles.mono}>{publisher.signer.fingerprint}</span> },
                  { label: PUBLISH_COPY.key.readyEpochSerial, value: PUBLISH_COPY.key.readyEpochSerialValue(publisher.epoch, publisher.serial) },
                  { label: PUBLISH_COPY.key.readyBackupKeys, value: PUBLISH_COPY.key.readyBackupKeysValue(publisher.backup_keys.length) },
                  { label: PUBLISH_COPY.key.readyBackupStatus, value: PUBLISH_COPY.key.readyBackupExported },
                ]}
              />
            </Inset>
            <p className={styles.hint}>{PUBLISH_COPY.key.manageHint}</p>
            <div className={styles.inlineActions}>
              <Button
                variant="ghost"
                size="sm"
                icon="folder-open"
                onClick={() => props.onManagePanel(props.managePanel === "import" ? "none" : "import")}
              >
                {props.managePanel === "import" ? PUBLISH_COPY.key.closePanel : PUBLISH_COPY.key.openImport}
              </Button>
              <Button
                variant="ghost"
                size="sm"
                icon="refresh"
                onClick={() => props.onManagePanel(props.managePanel === "rotate" ? "none" : "rotate")}
              >
                {props.managePanel === "rotate" ? PUBLISH_COPY.key.closePanel : PUBLISH_COPY.key.openRotate}
              </Button>
            </div>

            {props.managePanel === "import" && (
              <ImportBackupPanel
                importPath={props.importPath}
                onImportPath={props.onImportPath}
                onPickImportPath={props.onPickImportPath}
                importPassphrase={props.importPassphrase}
                onImportPassphrase={props.onImportPassphrase}
                importLink={props.importLink}
                onImportLink={props.onImportLink}
                importKeyReason={props.importKeyReason}
                keyBusy={props.keyBusy}
                onImportBackup={props.onImportBackup}
              />
            )}

            {props.managePanel === "rotate" && (
              <div className={styles.subPanel}>
                <SectionTitle level={3}>{PUBLISH_COPY.key.rotateTitle}</SectionTitle>
                <WarnNote>{PUBLISH_COPY.key.rotateWarning}</WarnNote>
                <Field label={PUBLISH_COPY.key.rotateOldBackupLabel}>
                  <div className={styles.pathRow}>
                    <TextInput
                      value={props.rotateOldPath}
                      onChange={props.onRotateOldPath}
                      placeholder={PUBLISH_COPY.key.importPathPlaceholder}
                    />
                    <Button variant="secondary" size="md" icon="folder-open" onClick={props.onPickRotateOldPath}>
                      {PUBLISH_COPY.key.chooseBackupFile}
                    </Button>
                  </div>
                </Field>
                <Field label={PUBLISH_COPY.key.passphraseLabel}>
                  <TextInput
                    type="password"
                    value={props.rotatePassphrase}
                    onChange={props.onRotatePassphrase}
                    placeholder={PUBLISH_COPY.key.passphrasePlaceholder}
                    autoComplete="current-password"
                    spellCheck={false}
                  />
                </Field>
                <Field label={PUBLISH_COPY.key.rotateNewBackupLabel}>
                  <div className={styles.pathRow}>
                    <TextInput
                      value={props.rotateNewPath}
                      onChange={props.onRotateNewPath}
                      placeholder={PUBLISH_COPY.key.backupSavePlaceholder}
                    />
                    <Button variant="secondary" size="md" icon="folder" onClick={props.onPickRotateNewPath}>
                      {PUBLISH_COPY.key.chooseSavePath}
                    </Button>
                  </div>
                </Field>
                <div className={styles.inlineActions}>
                  <Button
                    variant="secondary"
                    icon="refresh"
                    loading={props.keyBusy}
                    disabledReason={props.rotateKeyReason}
                    onClick={props.onRotateKey}
                  >
                    {props.keyBusy ? PUBLISH_COPY.key.rotatingAction : PUBLISH_COPY.key.rotateAction}
                  </Button>
                </div>
              </div>
            )}
          </>
        )}
      </section>

      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.output.sectionTitle}</SectionTitle>
        <Field label={PUBLISH_COPY.output.destinationLabel} hint={PUBLISH_COPY.output.destinationHint}>
          <div className={styles.pathRow}>
            <TextInput
              value={props.destination}
              onChange={props.onDestination}
              placeholder={PUBLISH_COPY.output.destinationPlaceholder}
            />
            <Button variant="secondary" size="md" icon="folder-open" onClick={props.onPickDestination}>
              {PUBLISH_COPY.output.chooseFolder}
            </Button>
          </div>
        </Field>
        <Field label={PUBLISH_COPY.output.signPassphraseLabel} hint={PUBLISH_COPY.output.signPassphraseHint}>
          <TextInput
            type="password"
            value={props.signPassphrase}
            onChange={props.onSignPassphrase}
            placeholder={PUBLISH_COPY.output.signPassphrasePlaceholder}
            autoComplete="current-password"
            spellCheck={false}
          />
        </Field>
      </section>
    </div>
  );
}

interface ImportBackupPanelProps {
  importPath: string;
  onImportPath(v: string): void;
  onPickImportPath(): void;
  importPassphrase: string;
  onImportPassphrase(v: string): void;
  importLink: string;
  onImportLink(v: string): void;
  importKeyReason: string | undefined;
  keyBusy: boolean;
  onImportBackup(): void;
}

function ImportBackupPanel(props: ImportBackupPanelProps) {
  return (
    <div className={styles.subPanel}>
      <SectionTitle level={3}>{PUBLISH_COPY.key.importTitle}</SectionTitle>
      <Field label={PUBLISH_COPY.key.importPathLabel}>
        <div className={styles.pathRow}>
          <TextInput value={props.importPath} onChange={props.onImportPath} placeholder={PUBLISH_COPY.key.importPathPlaceholder} />
          <Button variant="secondary" size="md" icon="folder-open" onClick={props.onPickImportPath}>
            {PUBLISH_COPY.key.chooseBackupFile}
          </Button>
        </div>
      </Field>
      <Field label={PUBLISH_COPY.key.passphraseLabel}>
        <TextInput
          type="password"
          value={props.importPassphrase}
          onChange={props.onImportPassphrase}
          placeholder={PUBLISH_COPY.key.passphrasePlaceholder}
          autoComplete="current-password"
          spellCheck={false}
        />
      </Field>
      <Field label={PUBLISH_COPY.key.importLinkLabel}>
        <TextInput value={props.importLink} onChange={props.onImportLink} placeholder={PUBLISH_COPY.key.importLinkPlaceholder} />
      </Field>
      <div className={styles.inlineActions}>
        <Button variant="secondary" icon="folder-open" loading={props.keyBusy} disabledReason={props.importKeyReason} onClick={props.onImportBackup}>
          {props.keyBusy ? PUBLISH_COPY.key.importingAction : PUBLISH_COPY.key.importAction}
        </Button>
      </div>
    </div>
  );
}
