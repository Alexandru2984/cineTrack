import { FileJson, FileSpreadsheet, UploadCloud, X } from 'lucide-react-native';
import { useState } from 'react';
import { Linking, Pressable, StyleSheet, View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { radius, spacing } from '@/constants/theme';
import { useStartFileImport, useStartImport } from '@/hooks/use-import';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { getErrorMessage } from '@/lib/http';
import {
  pickImportFiles,
  pickTVTimeImportFile,
  type ImportFileKind,
  type SelectedImportFile,
  type SelectedImportFiles,
} from '@/lib/import';
import type { ImportSource } from '@/types';

/** `exportPage` is where the service hands out the file. */
export const IMPORT_SERVICES: Record<ImportSource, { name: string; exportPage?: string }> = {
  letterboxd: { name: 'Letterboxd', exportPage: 'https://letterboxd.com/settings/data/' },
  imdb: { name: 'IMDb', exportPage: 'https://www.imdb.com/exports/' },
  myanimelist: {
    name: 'MyAnimeList',
    exportPage: 'https://myanimelist.net/panel.php?go=export',
  },
  tvtime: { name: 'TV Time' },
};

export function FileImportForm({
  source,
  onStarted,
}: {
  source: Exclude<ImportSource, 'tvtime'>;
  onStarted: (jobId: string) => void;
}) {
  const theme = useTheme();
  const t = useT();
  const startImport = useStartFileImport();
  const [files, setFiles] = useState<SelectedImportFile[]>([]);
  const [selectionError, setSelectionError] = useState<string | null>(null);
  const { name, exportPage } = IMPORT_SERVICES[source];

  const choose = async () => {
    setSelectionError(null);
    startImport.reset();
    try {
      const selected = await pickImportFiles();
      if (selected) setFiles(selected);
    } catch (error) {
      setSelectionError(getErrorMessage(error, t('imports.selectError')));
    }
  };

  return (
    <View style={styles.form}>
      <AppButton
        label={t('imports.openExport', { service: name })}
        variant="secondary"
        onPress={() => void Linking.openURL(exportPage!).catch(() => undefined)}
      />
      <AppText>{t(`imports.steps_${source}`)}</AppText>
      <AppText variant="caption" muted>
        {t(`imports.brings_${source}`)} {t('imports.nothingReplaced')}
      </AppText>
      <AppButton label={t('imports.chooseFiles')} variant="secondary" onPress={() => void choose()} />
      {files.length > 0 ? (
        <AppText variant="label">
          {t('imports.chosen', { files: files.map((file) => file.name).join(', ') })}
        </AppText>
      ) : null}
      {selectionError || startImport.error ? (
        <AppText variant="caption" accessibilityRole="alert" style={{ color: theme.danger }}>
          {selectionError ?? getErrorMessage(startImport.error, t('imports.startError'))}
        </AppText>
      ) : null}
      <AppButton
        label={t('imports.start')}
        icon={<UploadCloud color="#FFFFFF" size={18} />}
        loading={startImport.isPending}
        disabled={files.length === 0}
        onPress={() =>
          startImport.mutate(files, { onSuccess: ({ job_id: jobId }) => onStarted(jobId) })
        }
      />
    </View>
  );
}

// File names stay verbatim (they must match the TV Time export); only the
// descriptions are localized, via the i18n key referenced here.
const fileCopy: Record<
  ImportFileKind,
  { label: string; detailKey: string; icon: typeof FileJson }
> = {
  shows: {
    label: 'shows.json',
    detailKey: 'imports.detailShows',
    icon: FileJson,
  },
  movies: {
    label: 'movies.json',
    detailKey: 'imports.detailMovies',
    icon: FileJson,
  },
  rewatches: {
    label: 'rewatched_episode.csv',
    detailKey: 'imports.detailRewatches',
    icon: FileSpreadsheet,
  },
};

export function TvTimeImportForm({ onStarted }: { onStarted: (jobId: string) => void }) {
  const theme = useTheme();
  const t = useT();
  const startImport = useStartImport();
  const [files, setFiles] = useState<SelectedImportFiles>({});
  const [selectionError, setSelectionError] = useState<string | null>(null);

  const choose = async (kind: ImportFileKind) => {
    setSelectionError(null);
    try {
      const selected = await pickTVTimeImportFile(kind);
      if (selected) setFiles((current) => ({ ...current, [kind]: selected }));
    } catch (error) {
      setSelectionError(getErrorMessage(error, t('imports.selectError')));
    }
  };

  return (
    <View style={styles.form}>
      <AppText muted>{t('imports.tvTimeIntro')}</AppText>
      {(Object.keys(fileCopy) as ImportFileKind[]).map((kind) => (
        <ImportFileRow
          key={kind}
          kind={kind}
          file={files[kind] ?? null}
          onChoose={() => void choose(kind)}
          onRemove={() => setFiles((current) => ({ ...current, [kind]: undefined }))}
        />
      ))}

      <AppText variant="caption" muted>
        {t('imports.selectHint')}
      </AppText>
      {selectionError || startImport.error ? (
        <AppText variant="caption" style={{ color: theme.danger }}>
          {selectionError ?? getErrorMessage(startImport.error, t('imports.startError'))}
        </AppText>
      ) : null}
      <AppButton
        label={t('imports.start')}
        icon={<UploadCloud color="#FFFFFF" size={18} />}
        loading={startImport.isPending}
        disabled={!files.shows && !files.movies}
        onPress={() =>
          startImport.mutate(files, { onSuccess: ({ job_id: jobId }) => onStarted(jobId) })
        }
      />
    </View>
  );
}

function ImportFileRow({
  kind,
  file,
  onChoose,
  onRemove,
}: {
  kind: ImportFileKind;
  file: SelectedImportFile | null;
  onChoose: () => void;
  onRemove: () => void;
}) {
  const theme = useTheme();
  const t = useT();
  const copy = fileCopy[kind];
  const Icon = copy.icon;
  return (
    <View
      style={[
        styles.fileRow,
        { borderColor: file ? theme.primary : theme.border, backgroundColor: theme.elevated },
      ]}
    >
      <Icon color={file ? theme.primary : theme.mutedText} size={22} />
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('imports.chooseAria', { file: copy.label })}
        onPress={onChoose}
        style={styles.fileCopy}
      >
        <AppText variant="label">{file?.name ?? copy.label}</AppText>
        <AppText variant="caption" muted numberOfLines={1}>
          {file ? formatFileSize(file.size, t('imports.fileSelected')) : t(copy.detailKey)}
        </AppText>
      </Pressable>
      {file ? (
        <Pressable
          accessibilityRole="button"
          accessibilityLabel={t('imports.removeAria', { file: copy.label })}
          hitSlop={8}
          onPress={onRemove}
          style={styles.removeButton}
        >
          <X color={theme.mutedText} size={20} />
        </Pressable>
      ) : null}
    </View>
  );
}

function formatFileSize(size: number | null, selectedLabel: string) {
  if (size === null) return selectedLabel;
  if (size < 1024) return `${size} B`;
  if (size < 1024 * 1024) return `${Math.ceil(size / 1024)} KB`;
  return `${(size / (1024 * 1024)).toFixed(1)} MB`;
}

const styles = StyleSheet.create({
  form: { gap: spacing.md },
  fileRow: {
    minHeight: 70,
    borderWidth: 1,
    borderRadius: radius.md,
    padding: spacing.md,
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.md,
  },
  fileCopy: { flex: 1, gap: 2 },
  removeButton: {
    width: 40,
    height: 40,
    alignItems: 'center',
    justifyContent: 'center',
  },
});
