import { useEffect, useState } from 'react';
import { invoke } from '@tauri-apps/api/core';
import { useTranslation } from 'react-i18next';
import clsx from 'clsx';
import { Invokes } from '../../../types/invokes';
import Text from '../../ui/Text';
import { TextColors, TextVariants, TextWeights } from '../../../types/typography';
import type { ParseKeys } from 'i18next';

type CredentialStatus = 'trusted' | 'valid' | 'invalid' | 'remote' | 'none' | 'unsupported' | 'error';

export interface ContentCredentials {
  status: CredentialStatus;
  present: boolean;
  supported: boolean;
  validationState: string | null;
  trustList: string | null;
  failureCodes: string[];
  signer: string | null;
  signerCommonName: string | null;
  signedAt: string | null;
  signatureAlg: string | null;
  claimGenerator: string | null;
  claimVersion: number | null;
  title: string | null;
  format: string | null;
  actions: string[];
  digitalSourceTypes: string[];
  aiGenerated: boolean;
  ingredientCount: number;
  ingredientTitles: string[];
  manifestCount: number;
  remoteManifestUrl: string | null;
  error: string | null;
}

const STATUS_DOT: Record<CredentialStatus, string> = {
  trusted: 'bg-green-400',
  valid: 'bg-yellow-400',
  invalid: 'bg-red-400',
  error: 'bg-red-400',
  remote: 'bg-blue-400',
  none: 'bg-text-secondary/40',
  unsupported: 'bg-text-secondary/40',
};

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex justify-between items-start gap-4 py-1.5 px-2 rounded-md hover:bg-card-active transition-colors">
      <Text variant={TextVariants.small} color={TextColors.secondary} weight={TextWeights.medium} className="shrink-0">
        {label}
      </Text>
      <Text
        variant={TextVariants.small}
        color={TextColors.primary}
        className="break-words min-w-0 text-right select-text"
        data-tooltip={value.length > 60 ? value : undefined}
      >
        {value}
      </Text>
    </div>
  );
}

function formatDate(value: string | null) {
  if (!value) return null;
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : date.toLocaleString(undefined, { dateStyle: 'medium', timeStyle: 'short' });
}

/** Extensions the backend reader can inspect (mirrors `mime_for_path` in reader.rs). */
const C2PA_EXTENSIONS = new Set([
  'jpg',
  'jpeg',
  'jpe',
  'png',
  'tif',
  'tiff',
  'dng',
  'arw',
  'nef',
  'webp',
  'jxl',
  'avif',
  'heic',
  'heif',
]);

export const supportsContentCredentials = (path: string) =>
  C2PA_EXTENSIONS.has(path.split('?vc=')[0].split('.').pop()?.toLowerCase() ?? '');

/** Readable fallback for protocol codes without a translation, e.g. c2pa.color_adjustments. */
const humanize = (code: string) =>
  code
    .replace(/^c2pa\./, '')
    .replace(/([a-z])([A-Z])/g, '$1 $2')
    .replace(/[._]/g, ' ')
    .toLowerCase();

/** The local RapidRAW certificate is valid but untrusted by design: not an issue to show. */
const issueCodes = (data: ContentCredentials) =>
  data.failureCodes.filter((code) => !(data.status === 'valid' && code === 'signingCredential.untrusted'));

export default function ContentCredentialsSection({ path }: { path: string }) {
  const { t } = useTranslation();
  const [data, setData] = useState<ContentCredentials | null>(null);
  const [loading, setLoading] = useState(false);

  useEffect(() => {
    let cancelled = false;
    setData(null);
    setLoading(false);
    // Show "Checking…" only if the answer is slow, and skip requests while the
    // user is stepping quickly through the filmstrip.
    const spinner = setTimeout(() => !cancelled && setLoading(true), 150);
    const run = setTimeout(() => {
      invoke<ContentCredentials>(Invokes.ReadContentCredentials, { path })
        .then((result) => {
          if (!cancelled) setData(result);
        })
        .catch((err) => {
          if (!cancelled) console.error('Failed to read Content Credentials', err);
        })
        .finally(() => {
          if (!cancelled) {
            clearTimeout(spinner);
            setLoading(false);
          }
        });
    }, 120);
    return () => {
      cancelled = true;
      clearTimeout(spinner);
      clearTimeout(run);
    };
  }, [path]);

  const status: CredentialStatus | null = data?.status ?? null;
  const statusLabel = loading
    ? t('editor.metadata.contentCredentials.loading')
    : status
      ? t(`editor.metadata.contentCredentials.status.${status}` as ParseKeys)
      : t('editor.metadata.contentCredentials.status.error');

  const rows: Array<[string, string]> = [];
  const issueRows: Array<[string, string]> = [];
  if (data?.present) {
    const k = (key: string) => t(`editor.metadata.contentCredentials.${key}` as ParseKeys);
    const codeLabel = (group: 'action' | 'source', code: string) =>
      t(`editor.metadata.contentCredentials.${group}.${code.replace(/\./g, '_')}` as ParseKeys, {
        defaultValue: humanize(code),
      });
    if (data.signerCommonName) rows.push([k('signedBy'), data.signerCommonName]);
    if (data.signer && data.signer !== data.signerCommonName) rows.push([k('issuer'), data.signer]);
    const signedAt = formatDate(data.signedAt);
    if (signedAt) rows.push([k('signedAt'), signedAt]);
    if (data.claimGenerator) rows.push([k('generator'), data.claimGenerator]);
    if (data.title) rows.push([k('docTitle'), data.title]);
    if (data.format) rows.push([k('format'), data.format]);
    if (data.actions.length > 0)
      rows.push([k('actions'), [...new Set(data.actions)].map((a) => codeLabel('action', a)).join(', ')]);
    if (data.digitalSourceTypes.length > 0)
      rows.push([k('sourceType'), data.digitalSourceTypes.map((s) => codeLabel('source', s)).join(', ')]);
    if (data.ingredientCount > 0) {
      const titles = data.ingredientTitles.join(', ');
      rows.push([k('ingredients'), `${data.ingredientCount}${titles ? ` · ${titles}` : ''}`]);
    }
    if (data.trustList) {
      rows.push([
        k('trustList'),
        data.trustList === 'official'
          ? k('trustListOfficial')
          : data.trustList === 'interim'
            ? k('trustListInterim')
            : data.trustList === 'unknown'
              ? k('trustListUnknown')
              : data.trustList,
      ]);
    }
    if (data.remoteManifestUrl) rows.push([k('remoteUrl'), data.remoteManifestUrl]);
    const issues = issueCodes(data);
    if (issues.length > 0 || data.error) {
      issueRows.push([k('issues'), [...issues, ...(data.error ? [data.error] : [])].join(', ')]);
    }
  }
  // When the credentials fail, the reason comes first.
  const orderedRows = status === 'invalid' || status === 'error' ? [...issueRows, ...rows] : [...rows, ...issueRows];

  if (status === 'unsupported') return null;

  return (
    <div>
      <Text variant={TextVariants.heading} className="mb-3">
        {t('editor.metadata.contentCredentials.title')}
      </Text>
      <div className="bg-surface border border-surface rounded-xl p-3 flex flex-col gap-0.5 overflow-hidden">
        <div className="flex items-center gap-2 py-1.5 px-2">
          <span
            aria-hidden
            className={clsx(
              'w-2.5 h-2.5 rounded-full shrink-0',
              loading ? 'bg-text-secondary/40 animate-pulse' : status ? STATUS_DOT[status] : STATUS_DOT.error,
            )}
          />
          <Text variant={TextVariants.small} color={TextColors.primary} weight={TextWeights.medium}>
            {statusLabel}
          </Text>
          {data?.aiGenerated && (
            <span className="ml-auto shrink-0 whitespace-nowrap text-xs font-medium px-1.5 py-0.5 rounded-sm bg-bg-primary border border-surface text-text-primary">
              {t('editor.metadata.contentCredentials.aiGenerated')}
            </span>
          )}
        </div>
        {orderedRows.map(([label, value], i) => (
          <Row key={`${label}-${i}`} label={label} value={value} />
        ))}
      </div>
    </div>
  );
}
