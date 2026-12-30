import {
  Select,
  SelectContent,
  SelectItem,
  SelectTrigger,
  SelectValue,
} from "@/components/ui/select.js";
import { Switch } from "@/components/ui/switch.js";
import { SettingsGroupCard, SettingsRow } from "@/settings/SettingsPageParts.js";
import { useNibiIntl } from "@/i18n/IntlProvider.js";
import {
  setCompanionPreference,
  useCompanionPreferences,
  type CompanionAnimationMode,
  type CompanionMode,
} from "@/companion/companionPreferences.js";

const MODES: CompanionMode[] = ["auto", "perch", "working", "complete", "paused"];

/** 外观 › 小鸟伴侣：与「界面动效」同款行式布局，使用设置页现成控件。 */
export function CompanionSettingsRows() {
  const { intl } = useNibiIntl();
  const preferences = useCompanionPreferences();

  return (
    <SettingsGroupCard
      title={intl.formatMessage({ id: "settings.companion.title" })}
      description={intl.formatMessage({ id: "settings.companion.description" })}
    >
          <SettingsRow
            searchTarget="appearance.companionVisible"
            label={intl.formatMessage({ id: "settings.companion.visible" })}
            description={intl.formatMessage({
              id: "settings.companion.visibleDescription",
            })}
            control={
              <Switch
                aria-label={intl.formatMessage({ id: "settings.companion.visible" })}
                checked={preferences.visible}
                onCheckedChange={(checked) => setCompanionPreference("visible", checked)}
              />
            }
          />
          <SettingsRow
            searchTarget="appearance.companionMode"
            label={intl.formatMessage({ id: "settings.companion.mode" })}
            description={intl.formatMessage({
              id: "settings.companion.modeDescription",
            })}
            control={
              <Select
                value={preferences.mode}
                onValueChange={(value) =>
                  setCompanionPreference("mode", value as CompanionMode)
                }
              >
                <SelectTrigger size="lg" className="w-[260px] min-w-0 justify-between">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  {MODES.map((mode) => (
                    <SelectItem key={mode} value={mode}>
                      {intl.formatMessage({ id: `settings.companion.mode.${mode}` })}
                    </SelectItem>
                  ))}
                </SelectContent>
              </Select>
            }
          />
          <SettingsRow
            searchTarget="appearance.companionFollow"
            label={intl.formatMessage({ id: "settings.companion.follow" })}
            description={intl.formatMessage({
              id: "settings.companion.followDescription",
            })}
            control={
              <Switch
                aria-label={intl.formatMessage({ id: "settings.companion.follow" })}
                checked={preferences.follow}
                onCheckedChange={(checked) => setCompanionPreference("follow", checked)}
              />
            }
          />
          <SettingsRow
            searchTarget="appearance.companionFeathers"
            label={intl.formatMessage({ id: "settings.companion.feathers" })}
            description={intl.formatMessage({
              id: "settings.companion.feathersDescription",
            })}
            control={
              <Switch
                aria-label={intl.formatMessage({ id: "settings.companion.feathers" })}
                checked={preferences.feathers}
                onCheckedChange={(checked) => setCompanionPreference("feathers", checked)}
              />
            }
          />
          <SettingsRow
            searchTarget="appearance.companionAnimation"
            label={intl.formatMessage({ id: "settings.companion.animation" })}
            description={intl.formatMessage({
              id: "settings.companion.animationDescription",
            })}
            control={
              <Select
                value={preferences.animation}
                onValueChange={(value) =>
                  setCompanionPreference("animation", value as CompanionAnimationMode)
                }
              >
                <SelectTrigger size="lg" className="w-[260px] min-w-0 justify-between">
                  <SelectValue />
                </SelectTrigger>
                <SelectContent>
                  <SelectItem value="inherit">
                    {intl.formatMessage({ id: "settings.companion.animationInherit" })}
                  </SelectItem>
                  <SelectItem value="independent">
                    {intl.formatMessage({ id: "settings.companion.animationIndependent" })}
                  </SelectItem>
                  <SelectItem value="off">
                    {intl.formatMessage({ id: "settings.companion.animationOff" })}
                  </SelectItem>
                </SelectContent>
              </Select>
            }
          />
    </SettingsGroupCard>
  );
}
