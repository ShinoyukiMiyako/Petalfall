import { formatBytes } from "../../../domain/format";
import { useReflow } from "../../../lib/reflow";
import type { PublishPreviewDto, SyncPolicy } from "../../../state/queries/pack-publish";
import { Appear } from "../../../ui/Appear";
import { Badge } from "../../../ui/Badge";
import { Button } from "../../../ui/Button";
import { Callout } from "../../../ui/Callout";
import { Checkbox } from "../../../ui/Checkbox";
import { Field } from "../../../ui/Field";
import { SectionTitle } from "../../../ui/SectionTitle";
import { Select, type SelectOption } from "../../../ui/Select";
import { TabPanel, Tabs } from "../../../ui/Tabs";
import { Tag } from "../../../ui/Tag";
import { Textarea } from "../../../ui/Textarea";
import { TextInput } from "../../../ui/TextInput";
import { Toggle } from "../../../ui/Toggle";
import { PUBLISH_COPY } from "../publish-copy";
import styles from "../PublishPackModal.module.css";
import {
  effectiveSource,
  includedFilesOf,
  restrictedFileCount,
  type ConfigureField,
  type ConfigureIssue,
  type PublishDraft,
} from "./draft";
import { GroupsPanel, type GroupForms } from "./GroupsPanel";

const UNGROUPED_VALUE = "__ungrouped__";

export type ConfigTab = "basics" | "content" | "groups" | "release";

interface ConfigureStepProps extends GroupForms {
  tabsId: string;
  tab: ConfigTab;
  onTab(tab: ConfigTab): void;
  compact: boolean;
  preview: PublishPreviewDto;
  draft: PublishDraft;
  onDraft(next: PublishDraft): void;
  /** 要标红的问题：写在各字段下，并在所在分页的标签上加标记。 */
  flagged: readonly ConfigureIssue[];
  packIdLocked: boolean;
  filesOpen: boolean;
  onFilesOpen(open: boolean): void;
}

export function ConfigureStep({
  tabsId,
  tab,
  onTab,
  compact,
  preview,
  draft,
  onDraft,
  flagged,
  packIdLocked,
  filesOpen,
  onFilesOpen,
  groupForm,
  serverForm,
}: ConfigureStepProps) {
  const reflow = useReflow<HTMLDivElement>();
  const includedFiles = includedFilesOf(preview.files, draft.include);
  const platformCount = includedFiles.filter((f) => effectiveSource(f, draft.selfHostAll) === "platform").length;
  const ownerCount = includedFiles.length - platformCount;
  const restrictedCount = restrictedFileCount(preview.files, draft.include, draft.selfHostAll);

  const errorOf = (field: ConfigureField) => flagged.find((issue) => issue.field === field)?.message;
  // 角标本身不朗读，读屏要的说法另写在旁边
  const tabMark = (value: ConfigTab) =>
    flagged.some((issue) => issue.tab === value) ? (
      <>
        <Badge tone="danger" />
        <span className="sk-sr-only">{PUBLISH_COPY.sectionTabs.flagged}</span>
      </>
    ) : undefined;

  const toggleInclude = (entry: string, on: boolean) => {
    const next = new Set(draft.include);
    if (on) next.add(entry);
    else next.delete(entry);
    onDraft({ ...draft, include: next });
  };

  const setPolicy = (entry: string, policy: SyncPolicy) => {
    onDraft({ ...draft, policies: { ...draft.policies, [entry]: policy } });
  };

  const setFileGroup = (path: string, groupId: string) => {
    const next = { ...draft.fileGroups };
    if (groupId === UNGROUPED_VALUE) delete next[path];
    else next[path] = groupId;
    onDraft({ ...draft, fileGroups: next });
  };

  const groupOptions: SelectOption<string>[] = [
    { value: UNGROUPED_VALUE, label: PUBLISH_COPY.content.ungrouped },
    ...draft.groups.map((g) => ({ value: g.id, label: PUBLISH_COPY.content.groupOption(g.name, g.id) })),
  ];

  return (
    <div ref={reflow} className={styles.body}>
      <Tabs<ConfigTab>
        id={tabsId}
        value={tab}
        onChange={onTab}
        variant="pill"
        size="sm"
        ariaLabel={PUBLISH_COPY.sectionTabs.ariaLabel}
        items={[
          { value: "basics", label: PUBLISH_COPY.sectionTabs.basics, badge: tabMark("basics") },
          { value: "content", label: PUBLISH_COPY.sectionTabs.content },
          { value: "groups", label: PUBLISH_COPY.sectionTabs.groups },
          { value: "release", label: PUBLISH_COPY.sectionTabs.release, badge: tabMark("release") },
        ]}
      />

      <TabPanel tabsId={tabsId} value={tab} motion="card">
        {tab === "basics" && (
          <div className={styles.body}>
            <div className={styles.grid2} data-compact={compact ? "" : undefined}>
              <Field
                label={PUBLISH_COPY.basics.packIdLabel}
                hint={packIdLocked ? PUBLISH_COPY.basics.packIdLockedHint : PUBLISH_COPY.basics.packIdHint}
                error={errorOf("packId")}
              >
                <TextInput
                  data-publish-field="packId"
                  value={draft.packId}
                  onChange={(packId) => onDraft({ ...draft, packId })}
                  placeholder={PUBLISH_COPY.basics.packIdPlaceholder}
                  disabled={packIdLocked}
                  maxLength={64}
                  data-autofocus=""
                />
              </Field>
              <Field label={PUBLISH_COPY.basics.nameLabel} error={errorOf("name")}>
                <TextInput
                  data-publish-field="name"
                  value={draft.name}
                  onChange={(name) => onDraft({ ...draft, name })}
                  placeholder={PUBLISH_COPY.basics.namePlaceholder}
                  maxLength={64}
                />
              </Field>
            </div>

            <Field label={PUBLISH_COPY.basics.manifestUrlLabel} hint={PUBLISH_COPY.basics.manifestUrlHint} error={errorOf("manifestUrl")}>
              <TextInput
                data-publish-field="manifestUrl"
                value={draft.manifestUrl}
                onChange={(manifestUrl) => onDraft({ ...draft, manifestUrl })}
                placeholder={PUBLISH_COPY.basics.manifestUrlPlaceholder}
                type="url"
              />
            </Field>

            <Field label={PUBLISH_COPY.basics.filesBaseLabel} optional hint={PUBLISH_COPY.basics.filesBaseHint} error={errorOf("filesBase")}>
              <TextInput
                data-publish-field="filesBase"
                value={draft.filesBase}
                onChange={(filesBase) => onDraft({ ...draft, filesBase })}
                placeholder={PUBLISH_COPY.basics.filesBasePlaceholder}
                type="url"
              />
            </Field>

            <Toggle
              checked={draft.selfHostAll}
              onChange={(selfHostAll) => onDraft({ ...draft, selfHostAll })}
              label={PUBLISH_COPY.basics.selfHostAllLabel}
              description={PUBLISH_COPY.basics.selfHostAllHint}
            />

            <div className={styles.grid2} data-compact={compact ? "" : undefined}>
              <Field label={PUBLISH_COPY.basics.versionLabel} optional>
                <TextInput
                  value={draft.version}
                  onChange={(version) => onDraft({ ...draft, version })}
                  placeholder={PUBLISH_COPY.basics.versionPlaceholder}
                  maxLength={64}
                />
              </Field>
              <Field label={PUBLISH_COPY.basics.homepageLabel} optional error={errorOf("homepage")}>
                <TextInput
                  data-publish-field="homepage"
                  value={draft.homepage}
                  onChange={(homepage) => onDraft({ ...draft, homepage })}
                  placeholder={PUBLISH_COPY.basics.homepagePlaceholder}
                  type="url"
                />
              </Field>
            </div>

            <Field label={PUBLISH_COPY.basics.summaryLabel} optional>
              <Textarea
                value={draft.summary}
                onChange={(summary) => onDraft({ ...draft, summary })}
                placeholder={PUBLISH_COPY.basics.summaryPlaceholder}
                rows={2}
                maxLength={500}
              />
            </Field>

            <Field label={PUBLISH_COPY.basics.notesLabel} optional>
              <Textarea
                value={draft.notes}
                onChange={(notes) => onDraft({ ...draft, notes })}
                placeholder={PUBLISH_COPY.basics.notesPlaceholder}
                rows={3}
                maxLength={4000}
              />
            </Field>
          </div>
        )}

        {tab === "content" && (
          <div className={styles.body}>
            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.content.dirsTitle}</SectionTitle>
              <p className={styles.hint}>{PUBLISH_COPY.content.dirsHint}</p>
              <ul className={styles.entryList}>
                {preview.entries.map((entry) => {
                  const present = entry.files > 0;
                  const checked = draft.include.has(entry.entry);
                  const policy = draft.policies[entry.entry] ?? entry.policy;
                  const policyOptions: SelectOption<SyncPolicy>[] = entry.allowed.map((p) => ({
                    value: p,
                    label: PUBLISH_COPY.content.policyLabel[p],
                  }));
                  return (
                    <li key={entry.entry} className={styles.entryRow} data-compact={compact ? "" : undefined}>
                      <Checkbox
                        checked={checked}
                        onChange={(on) => toggleInclude(entry.entry, on)}
                        label={PUBLISH_COPY.content.entries[entry.entry] ?? entry.entry}
                      />
                      <span className={styles.entryStat} data-disabled={!present ? "" : undefined}>
                        {present ? PUBLISH_COPY.content.entryStat(entry.files, entry.bytes) : PUBLISH_COPY.content.emptyEntry}
                      </span>
                      <Select<SyncPolicy>
                        value={policy}
                        onChange={(next) => setPolicy(entry.entry, next)}
                        options={policyOptions}
                        size="sm"
                        disabled={!checked}
                        ariaLabel={PUBLISH_COPY.content.policyAria(entry.entry)}
                        className={styles.policySelect}
                      />
                    </li>
                  );
                })}
              </ul>
              <p className={styles.hint}>{PUBLISH_COPY.content.policyHint}</p>
            </section>

            <section className={styles.block}>
              <div className={styles.fileHeader}>
                <div>
                  <SectionTitle level={3}>{PUBLISH_COPY.content.filesTitle}</SectionTitle>
                  <p className={styles.hint}>{PUBLISH_COPY.content.filesSummary(includedFiles.length, platformCount, ownerCount)}</p>
                </div>
                <Button variant="ghost" size="sm" aria-expanded={filesOpen} onClick={() => onFilesOpen(!filesOpen)}>
                  {filesOpen ? PUBLISH_COPY.content.hideFiles : PUBLISH_COPY.content.showFiles}
                </Button>
              </div>
              <Appear>
                {restrictedCount > 0 && (
                  <Callout key="restricted" tone="info" fullText>
                    {PUBLISH_COPY.content.restrictedNote(restrictedCount)}
                  </Callout>
                )}
              </Appear>
              <Appear>
                {filesOpen && (
                  <div key="files-panel">
                    {includedFiles.length === 0 ? (
                      <p className={styles.hint}>{PUBLISH_COPY.content.noIncludedFiles}</p>
                    ) : (
                      <ul className={styles.fileList} aria-label={PUBLISH_COPY.content.filesTitle}>
                        {includedFiles.map((file) => {
                          const assigned = draft.fileGroups[file.path] ?? UNGROUPED_VALUE;
                          return (
                            <li key={file.path} className={styles.fileRow} data-compact={compact ? "" : undefined}>
                              <span className={styles.filePath} title={file.path}>
                                {file.path}
                              </span>
                              <span className={styles.fileSize}>{formatBytes(file.size)}</span>
                              <Tag size="sm" tone={effectiveSource(file, draft.selfHostAll) === "platform" ? "info" : "warn"}>
                                {PUBLISH_COPY.content.sourceLabel[effectiveSource(file, draft.selfHostAll)]}
                              </Tag>
                              {draft.groups.length > 0 && (
                                <Select<string>
                                  value={assigned}
                                  onChange={(gid) => setFileGroup(file.path, gid)}
                                  options={groupOptions}
                                  size="sm"
                                  ariaLabel={PUBLISH_COPY.content.fileGroupAria(file.path)}
                                  className={styles.fileGroupSelect}
                                />
                              )}
                            </li>
                          );
                        })}
                      </ul>
                    )}
                  </div>
                )}
              </Appear>
            </section>
          </div>
        )}

        {tab === "groups" && (
          <GroupsPanel draft={draft} compact={compact} groupForm={groupForm} serverForm={serverForm} />
        )}

        {tab === "release" && (
          <div className={styles.body}>
            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.release.validTitle}</SectionTitle>
              <Toggle
                checked={draft.validDaysEnabled}
                onChange={(validDaysEnabled) => onDraft({ ...draft, validDaysEnabled })}
                label={PUBLISH_COPY.release.validToggle}
                description={PUBLISH_COPY.release.validHint}
              />
              {draft.validDaysEnabled && (
                <Field label={PUBLISH_COPY.release.validDaysLabel} error={errorOf("validDays")}>
                  <TextInput
                    data-publish-field="validDays"
                    value={draft.validDays}
                    onChange={(validDays) => onDraft({ ...draft, validDays })}
                    placeholder={PUBLISH_COPY.release.validDaysPlaceholder}
                    suffix={PUBLISH_COPY.release.validDaysSuffix}
                  />
                </Field>
              )}
            </section>

            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.release.recommendedTitle}</SectionTitle>
              <div className={styles.grid2} data-compact={compact ? "" : undefined}>
                <Field label={PUBLISH_COPY.release.memoryLabel} optional error={errorOf("memoryMb")}>
                  <TextInput
                    data-publish-field="memoryMb"
                    value={draft.memoryMb}
                    onChange={(memoryMb) => onDraft({ ...draft, memoryMb })}
                    placeholder={PUBLISH_COPY.release.memoryPlaceholder}
                    suffix={PUBLISH_COPY.release.memorySuffix}
                  />
                </Field>
                <Field label={PUBLISH_COPY.release.javaLabel} optional error={errorOf("javaMajor")}>
                  <TextInput
                    data-publish-field="javaMajor"
                    value={draft.javaMajor}
                    onChange={(javaMajor) => onDraft({ ...draft, javaMajor })}
                    placeholder={PUBLISH_COPY.release.javaPlaceholder}
                  />
                </Field>
              </div>
            </section>

            <section className={styles.block}>
              <SectionTitle level={3}>{PUBLISH_COPY.release.lifecycleTitle}</SectionTitle>
              <Checkbox checked={draft.retired} onChange={(retired) => onDraft({ ...draft, retired })} label={PUBLISH_COPY.release.retiredLabel} />
              <p className={styles.hint}>{PUBLISH_COPY.release.retiredHint}</p>
              <Field label={PUBLISH_COPY.release.movedToLabel} optional hint={PUBLISH_COPY.release.movedToHint} error={errorOf("movedTo")}>
                <TextInput
                  data-publish-field="movedTo"
                  value={draft.movedTo}
                  onChange={(movedTo) => onDraft({ ...draft, movedTo })}
                  placeholder={PUBLISH_COPY.release.movedToPlaceholder}
                  type="url"
                />
              </Field>
            </section>
          </div>
        )}
      </TabPanel>
    </div>
  );
}
