import { useState } from "react";
import { Button } from "../../../ui/Button";
import { Checkbox } from "../../../ui/Checkbox";
import { Field } from "../../../ui/Field";
import { SectionTitle } from "../../../ui/SectionTitle";
import { Tag } from "../../../ui/Tag";
import { TextInput } from "../../../ui/TextInput";
import { WarnNote } from "../../../ui/WarnNote";
import { PUBLISH_COPY } from "../publish-copy";
import styles from "../PublishPackModal.module.css";
import type { PublishDraft } from "./draft";

const GROUP_ID_RE = /^[a-z0-9-]{1,32}$/;
const MAX_GROUPS = 32;
const MAX_SERVERS = 16;

export interface GroupForms {
  groupForm: {
    id: string;
    name: string;
    summary: string;
    isDefault: boolean;
    error: string | null;
    onId(v: string): void;
    onName(v: string): void;
    onSummary(v: string): void;
    onDefault(v: boolean): void;
    onAdd(): void;
    onRemove(id: string): void;
  };
  serverForm: {
    name: string;
    address: string;
    error: string | null;
    onName(v: string): void;
    onAddress(v: string): void;
    onAdd(): void;
    onRemove(index: number): void;
  };
}

/** 由弹窗持有尚未添加的输入，切换页签或返回上一步时继续沿用。 */
export function useGroupForms(
  draft: PublishDraft | null,
  setDraft: (next: PublishDraft) => void,
): GroupForms {
  const [newGroupId, setNewGroupId] = useState("");
  const [newGroupName, setNewGroupName] = useState("");
  const [newGroupSummary, setNewGroupSummary] = useState("");
  const [newGroupDefault, setNewGroupDefault] = useState(false);
  const [groupError, setGroupError] = useState<string | null>(null);
  const [newServerName, setNewServerName] = useState("");
  const [newServerAddress, setNewServerAddress] = useState("");
  const [serverError, setServerError] = useState<string | null>(null);

  const addGroup = () => {
    if (draft === null) return;
    const id = newGroupId.trim();
    const name = newGroupName.trim();
    if (!GROUP_ID_RE.test(id)) {
      setGroupError(PUBLISH_COPY.validation.badGroupId);
      return;
    }
    if (draft.groups.some((g) => g.id === id)) {
      setGroupError(PUBLISH_COPY.validation.dupGroupId);
      return;
    }
    if (name === "") {
      setGroupError(PUBLISH_COPY.validation.needGroupName);
      return;
    }
    if (draft.groups.length >= MAX_GROUPS) return;
    const summary = newGroupSummary.trim();
    setDraft({
      ...draft,
      groups: [...draft.groups, { id, name, summary: summary === "" ? null : summary, default: newGroupDefault }],
    });
    setNewGroupId("");
    setNewGroupName("");
    setNewGroupSummary("");
    setNewGroupDefault(false);
    setGroupError(null);
  };

  const removeGroup = (groupId: string) => {
    if (draft === null) return;
    const nextFileGroups: Record<string, string> = {};
    for (const [path, gid] of Object.entries(draft.fileGroups)) {
      if (gid !== groupId) nextFileGroups[path] = gid;
    }
    setDraft({
      ...draft,
      groups: draft.groups.filter((g) => g.id !== groupId),
      fileGroups: nextFileGroups,
    });
  };

  const addServer = () => {
    if (draft === null) return;
    const name = newServerName.trim();
    const address = newServerAddress.trim();
    if (name === "") {
      setServerError(PUBLISH_COPY.validation.needServerName);
      return;
    }
    if (address === "") {
      setServerError(PUBLISH_COPY.validation.needServerAddress);
      return;
    }
    if (draft.servers.length >= MAX_SERVERS) return;
    setDraft({
      ...draft,
      servers: [...draft.servers, { name, address }],
    });
    setNewServerName("");
    setNewServerAddress("");
    setServerError(null);
  };

  const removeServer = (index: number) => {
    if (draft === null) return;
    setDraft({
      ...draft,
      servers: draft.servers.filter((_, i) => i !== index),
    });
  };

  return {
    groupForm: {
      id: newGroupId,
      name: newGroupName,
      summary: newGroupSummary,
      isDefault: newGroupDefault,
      error: groupError,
      onId: setNewGroupId,
      onName: setNewGroupName,
      onSummary: setNewGroupSummary,
      onDefault: setNewGroupDefault,
      onAdd: addGroup,
      onRemove: removeGroup,
    },
    serverForm: {
      name: newServerName,
      address: newServerAddress,
      error: serverError,
      onName: setNewServerName,
      onAddress: setNewServerAddress,
      onAdd: addServer,
      onRemove: removeServer,
    },
  };
}

interface GroupsPanelProps extends GroupForms {
  draft: PublishDraft;
  compact: boolean;
}

export function GroupsPanel({ draft, compact, groupForm, serverForm }: GroupsPanelProps) {
  return (
    <div className={styles.body}>
      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.groups.title}</SectionTitle>
        <p className={styles.hint}>{PUBLISH_COPY.groups.hint}</p>
        <div className={styles.subPanel}>
          <div className={styles.grid2} data-compact={compact ? "" : undefined}>
            <Field label={PUBLISH_COPY.groups.idLabel}>
              <TextInput value={groupForm.id} onChange={groupForm.onId} placeholder={PUBLISH_COPY.groups.idPlaceholder} maxLength={32} />
            </Field>
            <Field label={PUBLISH_COPY.groups.nameLabel}>
              <TextInput value={groupForm.name} onChange={groupForm.onName} placeholder={PUBLISH_COPY.groups.namePlaceholder} maxLength={32} />
            </Field>
          </div>
          <Field label={PUBLISH_COPY.groups.summaryLabel} optional>
            <TextInput value={groupForm.summary} onChange={groupForm.onSummary} placeholder={PUBLISH_COPY.groups.summaryPlaceholder} maxLength={200} />
          </Field>
          <div className={styles.inlineActions}>
            <Checkbox checked={groupForm.isDefault} onChange={groupForm.onDefault} label={PUBLISH_COPY.groups.defaultLabel} />
            <Button variant="secondary" size="sm" icon="plus" onClick={groupForm.onAdd}>
              {PUBLISH_COPY.groups.addGroup}
            </Button>
          </div>
          {groupForm.error !== null && <WarnNote>{groupForm.error}</WarnNote>}
        </div>

        {draft.groups.length === 0 ? (
          <p className={styles.hint}>{PUBLISH_COPY.groups.emptyGroups}</p>
        ) : (
          <ul className={styles.itemList}>
            {draft.groups.map((group) => (
              <li key={group.id} className={styles.itemRow}>
                <div className={styles.itemMeta}>
                  <div className={styles.itemTitleRow}>
                    <span className={styles.itemTitle}>{group.name}</span>
                    <span className={styles.mono}>{group.id}</span>
                    {group.default && (
                      <Tag size="sm" tone="accent">
                        {PUBLISH_COPY.groups.defaultTag}
                      </Tag>
                    )}
                  </div>
                  {group.summary !== null && <span className={styles.hint}>{group.summary}</span>}
                </div>
                <Button variant="ghost" size="sm" onClick={() => groupForm.onRemove(group.id)}>
                  {PUBLISH_COPY.groups.removeGroup}
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>

      <section className={styles.block}>
        <SectionTitle level={3}>{PUBLISH_COPY.groups.serversTitle}</SectionTitle>
        <p className={styles.hint}>{PUBLISH_COPY.groups.serversHint}</p>
        <div className={styles.subPanel}>
          <div className={styles.grid2} data-compact={compact ? "" : undefined}>
            <Field label={PUBLISH_COPY.groups.serverNameLabel}>
              <TextInput value={serverForm.name} onChange={serverForm.onName} placeholder={PUBLISH_COPY.groups.serverNamePlaceholder} maxLength={64} />
            </Field>
            <Field label={PUBLISH_COPY.groups.serverAddressLabel}>
              <TextInput value={serverForm.address} onChange={serverForm.onAddress} placeholder={PUBLISH_COPY.groups.serverAddressPlaceholder} />
            </Field>
          </div>
          <div className={styles.inlineActions}>
            <Button variant="secondary" size="sm" icon="plus" onClick={serverForm.onAdd}>
              {PUBLISH_COPY.groups.addServer}
            </Button>
          </div>
          {serverForm.error !== null && <WarnNote>{serverForm.error}</WarnNote>}
        </div>

        {draft.servers.length === 0 ? (
          <p className={styles.hint}>{PUBLISH_COPY.groups.emptyServers}</p>
        ) : (
          <ul className={styles.itemList}>
            {draft.servers.map((srv, idx) => (
              <li key={`${srv.address}-${idx}`} className={styles.itemRow}>
                <div className={styles.itemMeta}>
                  <span className={styles.itemTitle}>{srv.name}</span>
                  <span className={styles.mono}>{srv.address}</span>
                </div>
                <Button variant="ghost" size="sm" onClick={() => serverForm.onRemove(idx)}>
                  {PUBLISH_COPY.groups.removeGroup}
                </Button>
              </li>
            ))}
          </ul>
        )}
      </section>
    </div>
  );
}
