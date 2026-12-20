// 外观：明暗、强调色、界面缩放、花瓣、樱花林全景、实例卡面的默认背景、减少动画、性能模式。全部写进启动器配置（跟随本机），
// 切换即时生效；写入失败时外观状态自己回到后端确认的值，这里只负责把原因交给外层提示。界面缩放由后端在写入时检查
// 当前显示器放不放得下，放不下的拒绝走同一条失败路径。

import { useBlockCatalog } from "../../../art/iso/catalog";
import { usePanoramaAvailable } from "../../../art/panorama/PanoramaBackdrop";
import { ACCENT_OPTIONS, MODE_OPTIONS } from "../../../copy/settings";
import { UI_SCALES, type Appearance } from "../../../domain/types";
import { useRunner } from "../../../shell/useRunner";
import { systemPrefersReducedMotion, useAppearance } from "../../../state/appearance";
import { Card } from "../../../ui/Card";
import { CardHeader } from "../../../ui/CardHeader";
import { SegmentedControl } from "../../../ui/SegmentedControl";
import { SettingRow } from "../../../ui/SettingRow";
import { Tag } from "../../../ui/Tag";
import { AccentSwatches } from "../../../ui/AccentSwatches";
import { Appear } from "../../../ui/Appear";
import { MODE_ICON, ModeCards } from "../../../ui/ModeCards";
import { Toggle } from "../../../ui/Toggle";
import { ArtDownload, useArtDownloadOffered } from "../../shared/cover-picker/ArtDownload";
import { APPEARANCE_COPY, COVER_STYLE_LABEL, saveFailed, UI_SCALE_LABEL } from "../copy";
import { RowFlow } from "../Flow";
import s from "../settings.module.css";

function useAppearanceWrite() {
  const { setAppearance } = useAppearance();
  const run = useRunner();
  return (name: string, patch: Partial<Appearance>) => void run(() => setAppearance(patch), saveFailed(name));
}

export function AppearanceSection() {
  const { appearance, reduced } = useAppearance();
  const write = useAppearanceWrite();
  const panoramaAvailable = usePanoramaAvailable();
  // 方块目录随材质源来去：没有目录就是本机还没有材质源，方块平铺画不出来
  const hasArt = useBlockCatalog() !== null;
  // 下载入口与封面方块选择框同一个条件：没有材质源之外，只有 1.20 之前的原版（推荐方块缺材质）、上次下载失败时也给
  const offersArtDownload = useArtDownloadOffered();
  const systemReduced = systemPrefersReducedMotion();
  // 性能模式同样让花瓣静止；两者都开着时点名性能模式，关掉「减少动画」花瓣也不会动
  const petalsDescription = appearance.performanceMode ? APPEARANCE_COPY.petalsPerformance : reduced ? APPEARANCE_COPY.petalsReduced : APPEARANCE_COPY.petalsDesc;
  return (
    <>
      <Card>
        <CardHeader title={APPEARANCE_COPY.modeTitle} subtitle={APPEARANCE_COPY.modeSubtitle} icon={MODE_ICON[appearance.mode]} />
        <ModeCards
          value={appearance.mode}
          accent={appearance.accent}
          options={MODE_OPTIONS}
          ariaLabel={APPEARANCE_COPY.modeTitle}
          onChange={(mode) => write(APPEARANCE_COPY.modeTitle, { mode })}
        />
      </Card>
      <Card>
        <CardHeader title={APPEARANCE_COPY.accentTitle} subtitle={APPEARANCE_COPY.accentSubtitle} icon="palette" />
        <AccentSwatches
          value={appearance.accent}
          options={ACCENT_OPTIONS}
          ariaLabel={APPEARANCE_COPY.accentTitle}
          onChange={(accent) => write(APPEARANCE_COPY.accentTitle, { accent })}
        />
      </Card>
      <Card>
        <CardHeader title={APPEARANCE_COPY.scaleTitle} subtitle={APPEARANCE_COPY.scaleSubtitle} icon="monitor" />
        <SegmentedControl
          value={appearance.uiScale}
          onChange={(uiScale) => write(APPEARANCE_COPY.scaleTitle, { uiScale })}
          ariaLabel={APPEARANCE_COPY.scaleTitle}
          options={UI_SCALES.map((scale) => ({ value: scale, label: UI_SCALE_LABEL[scale] }))}
        />
      </Card>
      <Card reflowEdge>
        <CardHeader title={APPEARANCE_COPY.motionTitle} icon="sparkle" />
        {/* 材质下完、目录载入后下载块退场，「减少动画」一行滑上去，而不是一帧跳上去 */}
        <RowFlow>
          <SettingRow title={APPEARANCE_COPY.petals} description={petalsDescription}>
            <Toggle checked={appearance.petals} onChange={(petals) => write(APPEARANCE_COPY.petals, { petals })} ariaLabel={APPEARANCE_COPY.petals} />
          </SettingRow>
          <SettingRow title={APPEARANCE_COPY.panorama} description={panoramaAvailable ? APPEARANCE_COPY.panoramaDesc : APPEARANCE_COPY.panoramaMissing}>
            <Toggle
              checked={appearance.panorama}
              onChange={(panorama) => write(APPEARANCE_COPY.panorama, { panorama })}
              ariaLabel={APPEARANCE_COPY.panorama}
              disabled={!panoramaAvailable}
            />
          </SettingRow>
          <SettingRow title={APPEARANCE_COPY.coverBackground} description={hasArt ? APPEARANCE_COPY.coverBackgroundDesc : APPEARANCE_COPY.coverBackgroundNoArt}>
            <SegmentedControl
              size="sm"
              value={appearance.coverBackground}
              onChange={(coverBackground) => write(APPEARANCE_COPY.coverBackground, { coverBackground })}
              ariaLabel={APPEARANCE_COPY.coverBackground}
              options={[
                { value: "art", label: COVER_STYLE_LABEL.art },
                { value: "texture", label: COVER_STYLE_LABEL.texture },
              ]}
            />
          </SettingRow>
          <Appear>{offersArtDownload && <ArtDownload key="art" compact />}</Appear>
          <SettingRow
            title={
              <span className={s.titleWithTag}>
                {APPEARANCE_COPY.reduceMotion}
                {systemReduced && (
                  <Tag size="sm" tone="info">
                    {APPEARANCE_COPY.systemReduced}
                  </Tag>
                )}
                {appearance.performanceMode && (
                  <Tag size="sm" tone="info">
                    {APPEARANCE_COPY.performanceModeOn}
                  </Tag>
                )}
              </span>
            }
            description={APPEARANCE_COPY.reduceMotionDesc}
          >
            <Toggle checked={appearance.reduceMotion} onChange={(reduceMotion) => write(APPEARANCE_COPY.reduceMotion, { reduceMotion })} ariaLabel={APPEARANCE_COPY.reduceMotion} />
          </SettingRow>
          <SettingRow title={APPEARANCE_COPY.performanceMode} description={APPEARANCE_COPY.performanceModeDesc}>
            <Toggle
              checked={appearance.performanceMode}
              onChange={(performanceMode) => write(APPEARANCE_COPY.performanceMode, { performanceMode })}
              ariaLabel={APPEARANCE_COPY.performanceMode}
            />
          </SettingRow>
        </RowFlow>
      </Card>
    </>
  );
}
