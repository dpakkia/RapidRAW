import { useId, useState } from 'react';
import { useTranslation } from 'react-i18next';
import Switch from '../../ui/Switch';
import Text from '../../ui/Text';
import { TextColors, TextVariants } from '../../../types/typography';
import { FileFormats } from '../../../types/export';

const ENABLED_KEY = 'rapidraw.contentCredentials.enabled';
const AUTHOR_KEY = 'rapidraw.contentCredentials.author';

function readStored(key: string): string | null {
  try {
    return window.localStorage.getItem(key);
  } catch {
    return null;
  }
}

function writeStored(key: string, value: string) {
  try {
    window.localStorage.setItem(key, value);
  } catch {
    // Storage unavailable: the choice simply is not remembered.
  }
}

export interface ContentCredentialsExportState {
  enabled: boolean;
  author: string;
  setEnabled(value: boolean): void;
  setAuthor(value: string): void;
}

/** Opt-in C2PA signing for JPEG exports (off by default, remembered per device). */
export function useContentCredentialsExport(): ContentCredentialsExportState {
  const [enabled, setEnabledState] = useState(() => readStored(ENABLED_KEY) === 'true');
  const [author, setAuthorState] = useState(() => readStored(AUTHOR_KEY) ?? '');
  return {
    enabled,
    author,
    setEnabled: (value) => {
      setEnabledState(value);
      writeStored(ENABLED_KEY, String(value));
    },
    setAuthor: (value) => {
      setAuthorState(value);
      writeStored(AUTHOR_KEY, value);
    },
  };
}

/** Fields merged into the export settings sent to the backend. */
export function contentCredentialsExportSettings(state: ContentCredentialsExportState, fileFormat: string) {
  const active = state.enabled && fileFormat === FileFormats.Jpeg;
  return {
    contentCredentials: active,
    contentCredentialsAuthor: active && state.author.trim() ? state.author.trim() : null,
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
        </div>
      )}
    </div>
  );
}
