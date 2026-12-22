import type { MockHandlers } from "../types";
import { resetInstanceState } from "./instances/state";
import { holds, setMockNameCharset } from "./instances/access";
import { recordHandlers } from "./instances/records";
import { settingsHandlers, templateHandlers } from "./instances/settings";
import { installHandlers, versionHandlers } from "./instances/install";
import { backupHandlers, folderHandlers, resetWorldAccess } from "./instances/worlds";
import { lifecycleHandlers, moveHandlers, resetMoveFailures } from "./instances/lifecycle";

export { setMockUnreadableBackupIndexes, persist } from "./instances/state";
export {
  NAME_MESSAGES,
  mockNameProblem,
  setMockNameCharset,
  checkMockName,
  mockVersionActivity,
  type MockInstanceHold,
  type MockChainHold,
  acquireMockInstance,
  acquireMockInstanceWithBases,
  mockInheritanceChain,
  assertMockSweepAllowed,
  withMockInstance,
  setMockVersionDirData,
} from "./instances/access";
export {
  mockInstanceFacts,
  mockInstanceModpack,
  setMockInstanceModpack,
  addMockInstance,
  setMockInstanceSignedPack,
  loseMockLoaderLibrary,
  loseMockCoverImage,
  addMockWorld,
  requireMockInstanceId,
  mockInstanceQuickPlay,
  mockWorkingDir,
  mockIsolated,
  mockInstanceWorlds,
  mockSelectedPacks,
  recordMockPack,
  mockPackContent,
  mockInstanceIds,
  mockInstanceSizes,
  cloneMockInstance,
  mockClonePreview,
  setMockInstanceVersion,
  mockInstanceSpec,
  brokenMessage,
  notReadyMessage,
} from "./instances/records";
export {
  MOCK_STEP_MS,
  MOCK_INSTALL_STEPS,
  mockInstallPlan,
  phase,
  phasesAfterDownloads,
  type MockDownloadPart,
  MOCK_DOWNLOAD_BATCH,
  fakeGroupedDownload,
  mockLibrariesThenAssets,
  fakeDownload,
} from "./instances/install";
export {
  checkMockWorldName,
  ensureMockGameClosed,
  ensureMockSharedWorldsSettled,
  markMockSavesRead,
  markMockSavesWritten,
  ensureMockSavesSettledForReading,
  ensureMockSavesFreeForWriting,
  ensureMockSavesFreeForLaunch,
  occupyMockSaves,
  ensureMockSharedSavesReadable,
  setMockIsolation,
  mockWorldTask,
  mockWorldsOf,
  setMockWorlds,
  requireMockWorld,
  mockFakePack,
  recordMockManualBackup,
  autoBackupMockWorlds,
  mockRevealedPaths,
  recordMockExport,
} from "./instances/worlds";
export {
  failNextMockBackupsMove,
  type MockGameDirDataProblem,
  setMockGameDirDataProblem,
  failNextMockMoveConfig,
  failNextMockMoveBaseRecord,
} from "./instances/lifecycle";

export const handlers: MockHandlers = {
  ...recordHandlers,
  ...settingsHandlers,
  ...installHandlers,
  ...templateHandlers,
  ...lifecycleHandlers,
  ...versionHandlers,
  ...backupHandlers,
  ...moveHandlers,
  ...folderHandlers,
};

export function reset(): void {
  resetInstanceState();
  holds.clear();
  resetMoveFailures();
  resetWorldAccess();
  setMockNameCharset(null);
}
