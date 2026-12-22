import { AnimatePresence } from "framer-motion";
import { useEffect, useMemo, useRef, useState } from "react";
import { hueOf } from "../../art/illustrations/seed";
import { packIconUrl } from "../../art/iso/catalog";
import { formatBytes } from "../../domain/format";
import { useLoadingGate } from "../../lib/loading-gate";
import { useReflow } from "../../lib/reflow";
import { useNav, useShell } from "../../shell/shell";
import { useRunner } from "../../shell/useRunner";
import { errorText } from "../../state/errors";
import { useLauncherActions, useLauncherSelector } from "../../state/launcher";
import {
  deduplicatePacksToShared,
  useGlobalPacks,
  type GlobalPackItemDto,
  type GlobalPackMountDto,
  type PackKindDto,
} from "../../state/queries/resource-hub";
import { findInstance } from "../../state/selectors";
import { InstanceAvatar } from "../../launch/InstanceAvatar";
import { Appear } from "../../ui/Appear";
import { Button } from "../../ui/Button";
import { Callout } from "../../ui/Callout";
import { Card } from "../../ui/Card";
import { EmptyState } from "../../ui/EmptyState";
import { IconButton } from "../../ui/IconButton";
import { List, ListRow } from "../../ui/ListRow";
import { Loadable } from "../../ui/Loadable";
import { SearchInput } from "../../ui/SearchInput";
import { SegmentedControl, type SegmentOption } from "../../ui/SegmentedControl";
import { Skeleton } from "../../ui/Skeleton";
import { Tag } from "../../ui/Tag";
import { Thumb } from "../../ui/Thumb";
import { GLOBAL_PACKS_COPY, RESOURCES_PAGE_COPY } from "./copy";
import { PackMountModal, PackRemoveModal, type MountDialogMode } from "./MountModal";
import { inGameInstances, promoteSource, type FolderGroups } from "./mount-selection";
import styles from "./resources.module.css";
import { UnreadableNotice } from "./UnreadableNotice";

type PackScope = "all" | "pooled" | "unpooled";

/** 清除 Minecraft 文本格式代码（§a、§l 等）并折叠多余空白。 */
function cleanPackText(raw: string | null): string | null {
  if (raw === null) return null;
  const cleaned = raw.replace(/§[0-9a-fk-or]/gi, "").replace(/\s+/g, " ").trim();
  return cleaned === "" ? null : cleaned;
}

function PacksSkeleton() {
  return (
    <div className={styles.packSkeletonList}>
      {Array.from({ length: 4 }, (_, i) => (
        <div key={i} className={styles.packSkeletonRow}>
          <Skeleton shape="square" size={44} />
          <Skeleton shape="text" lines={2} />
        </div>
      ))}
    </div>
  );
}

export function PacksTab({ kind }: { kind: PackKindDto }) {
  const kindCopy = kind === "resource_pack" ? GLOBAL_PACKS_COPY.resourcePack : GLOBAL_PACKS_COPY.shader;
  const thumbKind = kind === "resource_pack" ? "resourcepack" : "shader";
  const discoverKind = kind === "resource_pack" ? "resourcepack" : "shader";

  const catalogQuery = useGlobalPacks(kind);
  const gate = useLoadingGate(catalogQuery.status === "loading");
  const { pickFiles, registerFind } = useShell();
  const { go } = useNav();
  const actions = useLauncherActions();
  const run = useRunner();
  const stackFlow = useReflow<HTMLDivElement>();
  const searchRef = useRef<HTMLInputElement>(null);

  const [query, setQuery] = useState("");
  const [scope, setScope] = useState<PackScope>("all");
  const [deduping, setDeduping] = useState(false);
  const [mountDialog, setMountDialog] = useState<MountDialogMode | null>(null);
  const [removingItem, setRemovingItem] = useState<GlobalPackItemDto | null>(null);

  useEffect(() => registerFind(() => searchRef.current?.focus()), [registerFind]);

  const catalog = catalogQuery.status === "ready" ? catalogQuery.data : null;
  const items = catalog === null ? [] : catalog.items;
  const sharedFolders = catalog === null ? [] : catalog.shared_folders;

  const scopeOptions = useMemo((): SegmentOption<PackScope>[] => {
    const total = catalog === null ? null : catalog.total_items;
    const pooled = catalog === null ? null : catalog.pooled_items;
    const unpooled = catalog === null ? null : Math.max(0, catalog.total_items - catalog.pooled_items);
    return [
      { value: "all", label: GLOBAL_PACKS_COPY.scopes.all, count: total },
      { value: "pooled", label: GLOBAL_PACKS_COPY.scopes.pooled, count: pooled },
      { value: "unpooled", label: GLOBAL_PACKS_COPY.scopes.unpooled, count: unpooled },
    ];
  }, [catalog]);

  const visibleItems = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return items.filter((item) => {
      if (scope === "pooled" && !item.in_pool) return false;
      if (scope === "unpooled" && item.in_pool) return false;
      if (needle === "") return true;
      if (item.file_name.toLowerCase().includes(needle)) return true;
      const desc = cleanPackText(item.description);
      if (desc !== null && desc.toLowerCase().includes(needle)) return true;
      return item.instances.some((m) => m.instance_id.toLowerCase().includes(needle));
    });
  }, [items, query, scope]);

  const onImportClick = async () => {
    const picked = await pickFiles("pack");
    if (picked === null || picked.length === 0) return;
    setMountDialog({ mode: "import", paths: picked });
  };

  const onDeduplicate = async () => {
    setDeduping(true);
    const res = await run(() => deduplicatePacksToShared(kind), GLOBAL_PACKS_COPY.dedupeFailed);
    setDeduping(false);
    if (!res.ok) return;
    if (res.value.reclaimed_bytes > 0) {
      actions.toast("success", GLOBAL_PACKS_COPY.dedupeDone(res.value.merged_packs, res.value.reclaimed_bytes));
    } else {
      actions.toast("info", GLOBAL_PACKS_COPY.dedupeNone);
    }
  };

  return (
    <div ref={stackFlow} className={styles.stack}>
      <Appear>
        {catalog !== null && catalog.total_reclaimable_bytes > 0 && (
          <Callout
            key="dedupe"
            tone="info"
            icon="sparkle"
            action={
              <Button size="sm" loading={deduping} onClick={() => void onDeduplicate()}>
                {GLOBAL_PACKS_COPY.dedupeAction}
              </Button>
            }
          >
            <div className={styles.errorBody}>
              <span className={styles.errorTitle}>{GLOBAL_PACKS_COPY.dedupeTitle(catalog.total_reclaimable_bytes)}</span>
              <span className={styles.errorDetail}>{GLOBAL_PACKS_COPY.dedupeBody}</span>
            </div>
          </Callout>
        )}
      </Appear>

      <div className={styles.toolbar}>
        <div className={styles.toolbarLeft}>
          <SearchInput
            ref={searchRef}
            size="sm"
            className={styles.searchInput}
            value={query}
            placeholder={kindCopy.searchPlaceholder}
            aria-label={kindCopy.searchLabel}
            shortcut={["Ctrl", "F"]}
            onChange={setQuery}
          />
          <SegmentedControl<PackScope>
            size="sm"
            ariaLabel={GLOBAL_PACKS_COPY.scopeLabel}
            value={scope}
            options={scopeOptions}
            onChange={setScope}
          />
        </div>
        <div className={styles.toolbarRight}>
          <Button size="sm" icon="plus" onClick={() => void onImportClick()}>
            {kindCopy.importButton}
          </Button>
          <Button size="sm" variant="secondary" icon="compass" onClick={() => go({ page: "discover", kind: discoverKind })}>
            {kindCopy.discoverButton}
          </Button>
          <Button
            size="sm"
            variant="ghost"
            icon="refresh"
            loading={catalogQuery.status === "loading" || catalogQuery.refreshing}
            onClick={() => catalogQuery.reload()}
          >
            {GLOBAL_PACKS_COPY.refresh}
          </Button>
        </div>
      </div>

      <UnreadableNotice unreadable={catalog === null ? [] : catalog.unreadable} />

      <Card>
        <Loadable view={gate.view} skeleton={<PacksSkeleton />}>
          {() => {
            if (catalogQuery.status === "error") {
              return (
                <Callout
                  tone="danger"
                  announce
                  action={
                    <Button size="sm" variant="ghost" onClick={() => catalogQuery.reload()}>
                      {RESOURCES_PAGE_COPY.retry}
                    </Button>
                  }
                >
                  <div className={styles.errorBody}>
                    <span className={styles.errorTitle}>{GLOBAL_PACKS_COPY.readFailed}</span>
                    <span className={styles.errorDetail}>{errorText(catalogQuery.error)}</span>
                  </div>
                </Callout>
              );
            }
            if (items.length === 0) {
              return (
                <EmptyState
                  scene="enchanted-book"
                  title={kindCopy.emptyTitle}
                  body={kindCopy.emptyBody}
                  action={
                    <>
                      <Button size="sm" icon="plus" onClick={() => void onImportClick()}>
                        {kindCopy.importButton}
                      </Button>
                      <Button size="sm" variant="secondary" icon="compass" onClick={() => go({ page: "discover", kind: discoverKind })}>
                        {kindCopy.discoverButton}
                      </Button>
                    </>
                  }
                />
              );
            }
            if (visibleItems.length === 0) {
              return (
                <EmptyState
                  scene="search"
                  title={GLOBAL_PACKS_COPY.filteredEmptyTitle}
                  body={GLOBAL_PACKS_COPY.filteredEmptyBody}
                  action={
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => {
                        setQuery("");
                        setScope("all");
                      }}
                    >
                      {GLOBAL_PACKS_COPY.clearFilter}
                    </Button>
                  }
                />
              );
            }
            return (
              <List aria-label={kind === "resource_pack" ? RESOURCES_PAGE_COPY.tabs.resourcepacks : RESOURCES_PAGE_COPY.tabs.shaders}>
                {visibleItems.map((item) => (
                  <PackItemRow
                    key={item.key}
                    item={item}
                    thumbKind={thumbKind}
                    sharedFolders={sharedFolders}
                    onManage={() => setMountDialog({ mode: "manage", item })}
                    onPromote={(source) =>
                      setMountDialog({ mode: "promote", item, sourceInstance: source.instance_id, sourceFile: source.file_name })
                    }
                    onRemove={() => setRemovingItem(item)}
                    onJumpInstance={(id) => go({ page: "instance", id, tab: "resources" })}
                  />
                ))}
              </List>
            );
          }}
        </Loadable>
      </Card>

      <AnimatePresence>
        {mountDialog !== null && (
          <PackMountModal
            key="mount-modal"
            kind={kind}
            dialog={mountDialog}
            // 目录没读出来时只能打开导入，导入只增不减，不联动也不会误移除
            sharedFolders={sharedFolders}
            onClose={() => setMountDialog(null)}
          />
        )}
      </AnimatePresence>
      <AnimatePresence>
        {removingItem !== null && (
          <PackRemoveModal key="remove-modal" kind={kind} item={removingItem} onClose={() => setRemovingItem(null)} />
        )}
      </AnimatePresence>
    </div>
  );
}

function PackItemRow({
  item,
  thumbKind,
  sharedFolders,
  onManage,
  onPromote,
  onRemove,
  onJumpInstance,
}: {
  item: GlobalPackItemDto;
  thumbKind: "resourcepack" | "shader";
  sharedFolders: FolderGroups;
  onManage: () => void;
  onPromote: (source: GlobalPackMountDto) => void;
  onRemove: () => void;
  onJumpInstance: (id: string) => void;
}) {
  const state = useLauncherSelector((s) => s);
  const desc = cleanPackText(item.description);
  const source = promoteSource(item.instances, inGameInstances(state), sharedFolders);

  return (
    <ListRow
      size="lg"
      className={styles.packItem}
      leading={<Thumb url={item.icon === null ? null : packIconUrl(item.icon)} kind={thumbKind} hue={hueOf(item.file_name)} size={44} />}
      title={
        <span className={styles.packTitleRow}>
          <span className={styles.packName} title={item.file_name}>
            {item.file_name}
          </span>
          <span className={styles.packSize}>{formatBytes(item.size_bytes)}</span>
          {item.in_pool && (
            <Tag size="sm" tone="accent">
              {GLOBAL_PACKS_COPY.pooledTag}
            </Tag>
          )}
          {item.is_dir && <Tag size="sm">{GLOBAL_PACKS_COPY.folderTag}</Tag>}
          {item.reclaimable_bytes > 0 && (
            <Tag size="sm" tone="ok">
              {GLOBAL_PACKS_COPY.reclaimableTag(item.reclaimable_bytes)}
            </Tag>
          )}
        </span>
      }
      meta={
        <span className={styles.packMeta}>
          {desc !== null && (
            <span className={styles.packDesc} title={desc}>
              {desc}
            </span>
          )}
          <span className={styles.mountsRow}>
            {item.instances.length === 0 ? (
              <span className={styles.unmountedNote}>{GLOBAL_PACKS_COPY.unmountedHint}</span>
            ) : (
              item.instances.map((mount) => {
                const inst = findInstance(state, mount.instance_id);
                return (
                  <button
                    key={mount.instance_id}
                    type="button"
                    className={styles.mountChip}
                    data-active={mount.active || undefined}
                    onClick={() => onJumpInstance(mount.instance_id)}
                  >
                    {inst !== undefined && <InstanceAvatar instance={inst} size={24} status={false} lift={false} />}
                    <span className={styles.mountName} title={mount.instance_id}>
                      {mount.instance_id}
                    </span>
                    <span className={styles.mountSub}>
                      {`· ${mount.active ? GLOBAL_PACKS_COPY.activeTag : GLOBAL_PACKS_COPY.inactiveTag}`}
                    </span>
                    {item.in_pool && !mount.linked_to_pool && (
                      <span className={styles.mountSub}>{`· ${GLOBAL_PACKS_COPY.unlinkedHint}`}</span>
                    )}
                  </button>
                );
              })
            )}
          </span>
        </span>
      }
      trailing={
        <span className={styles.packActions}>
          {item.in_pool ? (
            <Button
              size="sm"
              variant="secondary"
              icon="layers"
              disabledReason={item.is_dir ? GLOBAL_PACKS_COPY.folderCannotShare : undefined}
              onClick={onManage}
            >
              {GLOBAL_PACKS_COPY.manageMounts}
            </Button>
          ) : (
            <Button
              size="sm"
              variant="secondary"
              icon="link"
              disabledReason={item.is_dir ? GLOBAL_PACKS_COPY.folderCannotShare : undefined}
              disabled={source === null && !item.is_dir}
              onClick={() => source !== null && onPromote(source)}
            >
              {GLOBAL_PACKS_COPY.promoteToPool}
            </Button>
          )}
          <IconButton
            icon="trash"
            size="sm"
            label={`${GLOBAL_PACKS_COPY.removeModal.title(item.file_name)}`}
            onClick={onRemove}
          />
        </span>
      }
    />
  );
}
