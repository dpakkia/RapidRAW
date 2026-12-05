// vf-release only: joins agent-api and c2pa. Not part of either branch.
//
// Exports started by the agent follow the same Content Credentials choice as the export panel:
// signing is on only if the user turned it on there (JPEG only), with the author written there.
// The agent cannot turn signing on or change the author.
//
// TODO(M7): the c2pa branch will move these two settings from the export panel's localStorage to
// the app's export settings/presets. When that lands, read them from there and delete the keys
// below (they must match ContentCredentialsExportOptions.tsx until then).
import { contentCredentialsExportSettings } from '../components/panel/right/ContentCredentialsExportOptions';
import { FileFormats } from '../types/export';

const ENABLED_KEY = 'rapidraw.contentCredentials.enabled';
const AUTHOR_KEY = 'rapidraw.contentCredentials.author';

const readStored = (key: string): string | null => {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
};

const noop = () => {};

/** Fields to merge into the agent's ExportSettings; `extension` is the bridge's ("jpg", "png"…). */
export function agentContentCredentials(extension: string) {
  const fileFormat = extension === 'jpg' || extension === 'jpeg' ? FileFormats.Jpeg : extension;
  return contentCredentialsExportSettings(
    {
      enabled: readStored(ENABLED_KEY) === 'true',
      author: readStored(AUTHOR_KEY) ?? '',
      setEnabled: noop,
      setAuthor: noop,
    },
    fileFormat,
  );
}
