// 插件清单声明的设置项：开关、单选（下拉）、数值（滑杆）。控件一改即写入，值的类型按清单声明交给后端：
// 开关写布尔、单选写选项值字符串、数值写数字；后端再按清单的类型与范围校验。

import { useState } from "react";
import { setSetting, type PluginSettingDto, type PluginSummaryDto } from "../../../state/plugins";
import { Select } from "../../../ui/Select";
import { SettingRow } from "../../../ui/SettingRow";
import { Slider } from "../../../ui/Slider";
import { Toggle } from "../../../ui/Toggle";
import { useSettingWrite } from "../write";
import { settingValue } from "./model";
import styles from "./plugins.module.css";

type Setting<K extends PluginSettingDto["type"]> = Extract<PluginSettingDto, { type: K }>;

/** 清单可能给出纯空白标题；控件的无障碍名不能为空，否则 Slider 会抛出参数异常。 */
function settingAriaLabel(setting: PluginSettingDto): string {
  if (setting.title.trim() !== "") return setting.title;
  if (setting.key.trim() !== "") return setting.key;
  return setting.type;
}

function ToggleSetting({ plugin, setting }: { plugin: PluginSummaryDto; setting: Setting<"toggle"> }) {
  const label = settingAriaLabel(setting);
  const write = useSettingWrite(settingValue(plugin, setting), label, (value: boolean) => setSetting(plugin.id, setting.key, value));
  return (
    <SettingRow title={setting.title}>
      <Toggle checked={write.value} onChange={write.set} ariaLabel={label} />
    </SettingRow>
  );
}

function ChoiceSetting({ plugin, setting }: { plugin: PluginSummaryDto; setting: Setting<"choice"> }) {
  const label = settingAriaLabel(setting);
  const committed = settingValue(plugin, setting);
  const write = useSettingWrite(committed, label, (value: string) => setSetting(plugin.id, setting.key, value));
  // 写入草稿或清单刷新时再次核对当前值仍在选项内，避免 Select 抛渲染异常
  const value = setting.options.some((option) => option.value === write.value)
    ? write.value
    : setting.options.some((option) => option.value === committed)
      ? committed
      : (setting.options[0]?.value ?? null);
  return (
    <SettingRow title={setting.title}>
      <Select<string>
        className={styles.select}
        size="sm"
        ariaLabel={label}
        value={value}
        onChange={write.set}
        options={setting.options.map((option) => ({ value: option.value, label: option.label }))}
      />
    </SettingRow>
  );
}

/** 读数直接写数字本身：单位由插件写进标题。 */
const formatNumber = (value: number) => String(value);

function NumberSetting({ plugin, setting }: { plugin: PluginSummaryDto; setting: Setting<"number"> }) {
  const label = settingAriaLabel(setting);
  const write = useSettingWrite(settingValue(plugin, setting), label, (value: number) => setSetting(plugin.id, setting.key, value));
  // 拖动期间读数实时跟随，松手才写入；拖离又拖回原值松手时经 onDragEnd 清除拖动状态
  const [dragging, setDragging] = useState<number | null>(null);
  return (
    <SettingRow title={setting.title} stackOnCompact>
      <Slider
        className={styles.slider}
        ariaLabel={label}
        min={setting.min}
        max={setting.max}
        step={setting.step}
        format={formatNumber}
        value={dragging === null ? write.value : dragging}
        onChange={setDragging}
        onCommit={(value) => {
          setDragging(null);
          if (value !== write.value) write.set(value);
        }}
        onDragEnd={() => setDragging(null)}
      />
    </SettingRow>
  );
}

export function PluginSettingsForm({ plugin }: { plugin: PluginSummaryDto }) {
  return (
    <div>
      {plugin.settings.map((setting) => {
        switch (setting.type) {
          case "toggle":
            return <ToggleSetting key={setting.key} plugin={plugin} setting={setting} />;
          case "choice":
            return <ChoiceSetting key={setting.key} plugin={plugin} setting={setting} />;
          case "number":
            return <NumberSetting key={setting.key} plugin={plugin} setting={setting} />;
        }
      })}
    </div>
  );
}
