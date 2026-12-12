// 安装预览：后端读包、验签、做完兼容检查并暂存后，把要装的是什么摆给用户看，确认后才安装。
// 固定写安装警示；权限按后果逐项列出，升级时标出新增项，通配主机标出范围；读类与联网同时出现时另起一行组合提示。

import { useState } from "react";
import { PLUGIN_COPY } from "../../../copy/plugins";
import { useRunner } from "../../../shell/useRunner";
import { useLauncherActions } from "../../../state/launcher";
import { install, type PluginInstallPreviewDto } from "../../../state/plugins";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { KV, type KVRow } from "../../../ui/KV";
import { Modal } from "../../../ui/Modal";
import { SectionTitle } from "../../../ui/SectionTitle";
import { INSTALL_PREVIEW_COPY as c, SOURCE_LABEL } from "./copy";
import { PermissionList, ReadsAndSendsNote } from "./PermissionViews";
import styles from "./plugins.module.css";

function signatureText(preview: PluginInstallPreviewDto): string {
  if (preview.signed) {
    if (preview.publisher_fingerprint === null) throw new Error(`已签名的插件 ${preview.id} 没有发布者指纹`);
    return c.signed(preview.publisher_fingerprint);
  }
  return preview.source === "folder" ? c.unsignedFolder : c.unsignedPackage;
}

function infoRows(preview: PluginInstallPreviewDto): KVRow[] {
  const rows: KVRow[] = [];
  if (preview.authors.length > 0) rows.push({ label: c.authors, value: c.authorNames(preview.authors.map((author) => author.name)) });
  rows.push({ label: c.source, value: SOURCE_LABEL[preview.source] }, { label: c.signature, value: signatureText(preview) }, { label: c.license, value: preview.license });
  if (preview.repository !== null) rows.push({ label: c.repository, value: preview.repository });
  return rows;
}

export function InstallPreviewDialog({ preview, onClose }: { preview: PluginInstallPreviewDto; onClose: () => void }) {
  const run = useRunner();
  const actions = useLauncherActions();
  const [installing, setInstalling] = useState(false);
  const upgrade = preview.installed_version !== null;
  const source = SOURCE_LABEL[preview.source];

  const submit = async () => {
    setInstalling(true);
    const outcome = await run(() => install(preview.token), c.installFailed);
    setInstalling(false);
    if (!outcome.ok) return;
    onClose();
    actions.toast("success", c.installed(outcome.value.name));
  };

  const footer = (
    <>
      <Button variant="ghost" onClick={onClose}>
        {c.cancel}
      </Button>
      <Button variant="primary" icon="download" loading={installing} onClick={() => void submit()}>
        {upgrade ? c.update : c.install}
      </Button>
    </>
  );

  return (
    <Modal
      open
      onClose={onClose}
      size="md"
      icon="box"
      title={preview.name}
      subtitle={preview.installed_version === null ? c.subtitleNew(preview.version, source) : c.subtitleUpgrade(preview.installed_version, preview.version, source)}
      footer={footer}
    >
      <div className={styles.stack}>
        {preview.description !== "" && <p className={styles.text}>{preview.description}</p>}
        <KV rows={infoRows(preview)} />
        <section className={styles.block}>
          <SectionTitle level={3}>{c.permissionsTitle}</SectionTitle>
          {preview.permissions.length === 0 ? (
            <p className={styles.text}>{c.noPermissions}</p>
          ) : (
            <PermissionList permissions={preview.permissions} added={upgrade ? preview.added_permissions : []} label={c.permissionsTitle} />
          )}
          {preview.reads_and_sends && <ReadsAndSendsNote />}
          {!preview.has_code && <p className={styles.text}>{c.noCode}</p>}
        </section>
        <Callout tone="warn" fullText>
          {PLUGIN_COPY.installWarning}
        </Callout>
      </div>
    </Modal>
  );
}
