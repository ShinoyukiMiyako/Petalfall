// 前置没有照办的说明：安装计划、更新 Mod 与补装前置的结果里，后端给的是种类与参数，句子在这里按界面语言写。

import type { SkipNoteDto } from "../ipc/mods";
import { selectCopy } from "../lib/i18n";
import * as enUS from "./dep-notes.en-US";
import * as zhCN from "./dep-notes.zh-CN";
import * as zhTW from "./dep-notes.zh-TW";

const { DEP_NOTE_COPY } = selectCopy({ "zh-CN": zhCN, "en-US": enUS, "zh-TW": zhTW });

const named = (project: string | null): string => (project === null ? DEP_NOTE_COPY.unnamed : project);

export function skipNoteText(note: SkipNoteDto): string {
  switch (note.kind) {
    case "missing_project_id":
      return DEP_NOTE_COPY.missingProjectId(note.file_name);
    case "pinned_gone":
      return DEP_NOTE_COPY.pinnedGone(note.project, note.version_id);
    case "no_compatible_version":
      return DEP_NOTE_COPY.noCompatibleVersion(note.project);
    case "project_gone":
      return DEP_NOTE_COPY.projectGone(note.project);
    case "held_back":
      return DEP_NOTE_COPY.heldBack(note.project, note.file_name);
    case "pin_older_than_installed":
      return DEP_NOTE_COPY.pinOlderThanInstalled(note.project, note.file_name);
    case "kept_existing":
      return DEP_NOTE_COPY.keptExisting(note.project, note.file_name);
    case "pin_incompatible":
      return DEP_NOTE_COPY.pinIncompatible(note.project, note.file_name);
    case "optional":
      return DEP_NOTE_COPY.optional;
    case "incompatible":
      return DEP_NOTE_COPY.incompatible(note.file_name, named(note.project));
    case "embedded":
      return DEP_NOTE_COPY.embedded(note.file_name, named(note.project));
    case "tool":
      return DEP_NOTE_COPY.tool(named(note.project));
    case "requirer_changed":
      return DEP_NOTE_COPY.requirerChanged(note.name);
  }
}
