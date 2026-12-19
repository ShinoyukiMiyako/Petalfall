// 前置没有照办的说明（英文）。出处与用途的说明见 dep-notes.zh-CN.ts。

import type { Copy } from "../lib/i18n";
import type * as zh from "./dep-notes.zh-CN";

export const DEP_NOTE_COPY = {
  unnamed: "an unidentified dependency",
  missingProjectId: (file) => `${file} has a required dependency with no project ID, so it can't be resolved automatically`,
  pinnedGone: (project, version) => `${project} wasn't added: the specified version ${version} is no longer on the platform`,
  noCompatibleVersion: (project) => `${project} wasn't added: it has no version compatible with this instance`,
  projectGone: (project) => `${project} wasn't added: it's no longer on the platform`,
  heldBack: (project, file) => `${project} was kept at its current version because of its update settings, not changed to the version ${file} specifies`,
  pinOlderThanInstalled: (project, file) => `${project} was kept at its newer current version, not changed to the older version ${file} specifies`,
  keptExisting: (project, file) => `${project} was kept at its current version because it can't be compared with the version ${file} specifies`,
  pinIncompatible: (project, file) => `The ${project} version specified by ${file} isn't compatible with this instance, so a compatible version is used instead`,
  optional: "An unidentified optional dependency wasn't installed automatically; add it yourself if you need it",
  incompatible: (file, project) => `${file} declares itself incompatible with ${project}; nothing was changed`,
  embedded: (file, project) => `${file} already includes ${project}, so it doesn't need to be installed separately`,
  tool: (project) => `The related tool ${project} wasn't installed automatically`,
  requirerChanged: (mod) => `${mod} was changed to another version or removed before its missing dependencies could be installed, so they weren't installed`,
} satisfies Copy<typeof zh.DEP_NOTE_COPY>;
