// 输入地址固定服务器：朋友发来的地址不在游戏的多人列表里时，从加号菜单打开这里填名称与地址。
// 地址的写法由后端校验，不合法时整体拒绝并经统一错误处理报出原因，弹窗留着改了再固定；名称留空由后端用地址代替。

import { useState } from "react";
import { ACTION_ERROR } from "../../copy/flows";
import { useRunner } from "../../shell/useRunner";
import { useLauncherActions } from "../../state/launcher";
import { Button } from "../../ui/Button";
import { Field } from "../../ui/Field";
import { AUTOFOCUS_ATTR, Modal } from "../../ui/Modal";
import { TextInput } from "../../ui/TextInput";
import { HOME_COPY } from "./copy";
import s from "./home.module.css";

export function PinAddressDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const actions = useLauncherActions();
  const run = useRunner();
  const [name, setName] = useState("");
  const [address, setAddress] = useState("");
  const [submitting, setSubmitting] = useState(false);
  const blocked = address.trim() === "" ? HOME_COPY.addressRequired : undefined;

  const submit = async () => {
    if (blocked !== undefined || submitting) return;
    setSubmitting(true);
    const result = await run(() => actions.pinServer({ name: name.trim(), address: address.trim(), instance: null }), ACTION_ERROR.servers);
    if (result.ok) onClose();
    else setSubmitting(false);
  };

  return (
    <Modal
      open={open}
      onClose={onClose}
      closeOnScrim={false}
      size="sm"
      icon="server"
      title={HOME_COPY.addressTitle}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            {HOME_COPY.cancel}
          </Button>
          <Button variant="primary" icon="pin" loading={submitting} disabledReason={blocked} onClick={() => void submit()}>
            {HOME_COPY.pinAction}
          </Button>
        </>
      }
    >
      <div className={s.addressForm}>
        <Field label={HOME_COPY.addressNameLabel} optional hint={HOME_COPY.addressNameHint}>
          <TextInput value={name} onChange={setName} spellCheck={false} autoComplete="off" onEnter={() => void submit()} {...{ [AUTOFOCUS_ATTR]: "" }} />
        </Field>
        <Field label={HOME_COPY.addressLabel}>
          <TextInput value={address} onChange={setAddress} placeholder={HOME_COPY.addressPlaceholder} spellCheck={false} autoComplete="off" onEnter={() => void submit()} />
        </Field>
      </div>
    </Modal>
  );
}
