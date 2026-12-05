import { useId } from 'react';
import { useTranslation } from 'react-i18next';
import Switch from '../../ui/Switch';
import Text from '../../ui/Text';
import { TextColors, TextVariants } from '../../../types/typography';
import { FileFormats } from '../../../types/export';

// Older builds kept these options in localStorage; they now live in the export
// settings (the "last used" export preset and saved presets, in settings.json).
const LEGACY_ENABLED_KEY = 'rapidraw.contentCredentials.enabled';
const LEGACY_AUTHOR_KEY = 'rapidraw.contentCredentials.author';

/** Reads and removes the legacy localStorage values, once. */
export function takeLegacyContentCredentials(): { enabled?: boolean; author?: string } | null {
  try {
    const enabled = window.localStorage.getItem(LEGACY_ENABLED_KEY);
    const author = window.localStorage.getItem(LEGACY_AUTHOR_KEY);
    if (enabled === null && author === null) return null;
    window.localStorage.removeItem(LEGACY_ENABLED_KEY);
    window.localStorage.removeItem(LEGACY_AUTHOR_KEY);
    return {
      enabled: enabled === null ? undefined : enabled === 'true',
      author: author ?? undefined,
    };
  } catch {
    return null;
  }
}

export interface ContentCredentialsExportState {
  enabled: boolean;
  author: string;
  setEnabled(value: boolean): void;
  setAuthor(value: string): void;
  /** Include a thumbnail of the untouched source shot (shows what was cropped or removed). */
  sourceThumbnail: boolean;
  setSourceThumbnail(value: boolean): void;
}

/** Fields merged into the export settings sent to the backend. */
export function contentCredentialsExportSettings(
  state: Pick<ContentCredentialsExportState, 'enabled' | 'author'> &
    Partial<Pick<ContentCredentialsExportState, 'sourceThumbnail'>>,
  fileFormat: string,
) {
  const active = state.enabled && fileFormat === FileFormats.Jpeg;
  return {
    contentCredentials: active,
    contentCredentialsAuthor: active && state.author.trim() ? state.author.trim() : null,
    contentCredentialsSourceThumbnail: active && (state.sourceThumbnail ?? false),
  };
}

interface Props {
  state: ContentCredentialsExportState;
  fileFormat: string;
  disabled: boolean;
}

export default function ContentCredentialsExportOptions({ state, fileFormat, disabled }: Props) {
  const { t } = useTranslation();
  const isJpeg = fileFormat === FileFormats.Jpeg;
  const authorId = useId();

  return (
    <div className="flex flex-col gap-2">
      <Switch
        checked={isJpeg && state.enabled}
        disabled={disabled || !isJpeg}
        label={t('export.contentCredentials.sign')}
        tooltip={t('export.contentCredentials.tooltip')}
        onChange={state.setEnabled}
        trackClassName="bg-surface"
      />
      {!isJpeg && (
        <Text variant={TextVariants.small} color={TextColors.secondary}>
          {t('export.contentCredentials.jpegOnly')}
        </Text>
      )}
      {isJpeg && state.enabled && (
        <div className="pl-2 border-l-2 border-surface space-y-2">
          <label htmlFor={authorId} className="block">
            <Text as="span" variant={TextVariants.label}>
              {t('export.contentCredentials.author')}
            </Text>
          </label>
          <input
            aria-describedby={`${authorId}-hint`}
            className="w-full bg-surface border border-surface rounded-md p-2 text-sm text-text-primary focus:ring-accent focus:border-accent disabled:opacity-50 disabled:cursor-not-allowed"
            disabled={disabled}
            id={authorId}
            maxLength={128}
            onChange={(e) => state.setAuthor(e.target.value)}
            placeholder={t('export.contentCredentials.authorPlaceholder')}
            type="text"
            value={state.author}
          />
          <Text id={`${authorId}-hint`} variant={TextVariants.small} color={TextColors.secondary}>
            {t('export.contentCredentials.authorHint')}
          </Text>
          <Switch
            checked={state.sourceThumbnail}
            disabled={disabled}
            label={t('export.contentCredentials.sourceThumbnail')}
            onChange={state.setSourceThumbnail}
            trackClassName="bg-surface"
          />
          {state.sourceThumbnail && (
            <Text variant={TextVariants.small} color={TextColors.secondary}>
              {t('export.contentCredentials.sourceThumbnailWarning')}
            </Text>
          )}
        </div>
      )}
    </div>
  );
}
