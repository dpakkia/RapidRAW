// vf-release only: joins agent-api and c2pa. Not part of either branch.
//
// Exports started by the agent follow the same Content Credentials choice as the export panel:
// the "last used" export preset (settings.json), where the panel keeps the switch and the author.
// Signing is on only if the user turned it on there (JPEG only). The agent cannot turn signing on
// or change the author. No preset yet, or an old build's choice not imported yet: off.
import { contentCredentialsExportSettings } from '../components/panel/right/ContentCredentialsExportOptions';
import { lastUsedPreset } from '../hooks/useExportSettings';
import { useSettingsStore } from '../store/useSettingsStore';
import { FileFormats } from '../types/export';

/** Fields to merge into the agent's ExportSettings; `extension` is the bridge's ("jpg", "png"…). */
export function agentContentCredentials(extension: string) {
  const preset = lastUsedPreset(useSettingsStore.getState().appSettings);
  const fileFormat = extension === 'jpg' || extension === 'jpeg' ? FileFormats.Jpeg : extension;
  return contentCredentialsExportSettings(
    { enabled: preset?.contentCredentials ?? false, author: preset?.contentCredentialsAuthor ?? '' },
    fileFormat,
  );
}
