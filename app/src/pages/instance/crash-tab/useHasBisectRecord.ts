import { bisectOutcomeOf, isBisecting, useCrashBisect } from "../../../state/crash-bisect";
import { useLauncherSelector } from "../../../state/launcher";

/** 换过游戏目录后，同名实例不能沿用原目录的排查进度或结论。 */
export function useHasBisectRecord(id: string): boolean {
  const bisect = useCrashBisect();
  const gameDir = useLauncherSelector((st) => st.settings === null ? null : st.settings.gameDir);
  if (gameDir === null) return false;
  return (bisect.active !== null && isBisecting(bisect.active, gameDir, id)) || bisectOutcomeOf(bisect, gameDir, id) !== undefined;
}
