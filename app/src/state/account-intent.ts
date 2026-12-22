import type { Account } from "../domain/adapt";
export const canChangeSkin = (account: Account): boolean => account.kind !== "offline" && account.status === "ok";
// 同页导航不会重挂账户页，已挂载时直接通知，跨页时暂存到首次挂载。
let pending: string | null = null;
let receive: ((uuid: string) => void) | undefined;
export function requestOpenSkinDialog(accountId: string): void {
  if (receive) receive(accountId);
  else pending = accountId;
}
export function consumeOpenSkinDialog(): string | null {
  const accountId = pending;
  pending = null;
  return accountId;
}
export function setSkinDialogReceiver(listener?: (uuid: string) => void): void { receive = listener; }
