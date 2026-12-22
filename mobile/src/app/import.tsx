import { CheckCircle2, Loader2, UploadCloud } from 'lucide-react-native';
import { useEffect, useRef, useState } from 'react';
import { ActivityIndicator, ScrollView, StyleSheet, View } from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';
import { useQueryClient } from '@tanstack/react-query';

import { AppText } from '@/components/app-text';
import { Chip } from '@/components/chip';
import { FileImportForm, IMPORT_SERVICES, TvTimeImportForm } from '@/components/import-forms';
import { ErrorState, LoadingState } from '@/components/screen-state';
import { SignedOutRedirect } from '@/components/signed-out-redirect';
import { radius, spacing } from '@/constants/theme';
import { useImportJob, useImportJobs } from '@/hooks/use-import';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { getErrorMessage } from '@/lib/http';
import { hasLocalSession, useAuthStore } from '@/store/auth';
import type { ImportJob, ImportSource } from '@/types';

const ORDER = ['letterboxd', 'imdb', 'myanimelist', 'tvtime'] as const;

const isActive = (job?: ImportJob | null) =>
  job?.status === 'pending' || job?.status === 'running';

export default function ImportScreen() {
  const theme = useTheme();
  const t = useT();
  const queryClient = useQueryClient();
  const status = useAuthStore((state) => state.status);
  const online = status === 'authenticated';
  const jobs = useImportJobs(online);
  const [source, setSource] = useState<ImportSource | null>(null);
  const [startedJobId, setStartedJobId] = useState<string | null>(null);
  const latestJob = jobs.data?.[0] ?? null;
  const activeJobId = startedJobId ?? (isActive(latestJob) ? latestJob!.id : null);
  const polledJob = useImportJob(activeJobId, online);
  const job = polledJob.data ?? latestJob;
  const active = isActive(job);
  // TV Time's is the one import that cannot be repeated.
  const tvTimeDone = [job, ...(jobs.data ?? [])].some(
    (other) => other?.source === 'tvtime' && other.status === 'completed',
  );
  const completedJob = useRef<string | null>(null);

  useEffect(() => {
    if (job?.status !== 'completed' || completedJob.current === job.id) return;
    completedJob.current = job.id;
    for (const key of [
      ['tracking'],
      ['history'],
      ['stats'],
      ['calendar'],
      ['up-next'],
      ['discovery'],
      ['imports', 'jobs'],
    ]) {
      void queryClient.invalidateQueries({ queryKey: key });
    }
  }, [job, queryClient]);

  if (!hasLocalSession(status)) return <SignedOutRedirect status={status} />;

  const started = (jobId: string) => {
    setStartedJobId(jobId);
    setSource(null);
  };

  return (
    <SafeAreaView
      style={[styles.safeArea, { backgroundColor: theme.background }]}
      edges={['bottom']}
    >
      <ScrollView contentContainerStyle={styles.content}>
        <View style={styles.intro}>
          <View style={[styles.heroIcon, { backgroundColor: theme.primarySoft }]}>
            <UploadCloud color={theme.primary} size={30} />
          </View>
          <AppText variant="title">{t('imports.title')}</AppText>
          <AppText muted>{t('imports.intro')}</AppText>
        </View>

        {!online ? (
          <View style={[styles.notice, { borderColor: theme.warning }]}>
            <AppText variant="label" style={{ color: theme.warning }}>
              {t('imports.offline')}
            </AppText>
          </View>
        ) : jobs.isLoading ? (
          <LoadingState label={t('imports.checkingPrevious')} />
        ) : jobs.isError ? (
          <ErrorState
            message={getErrorMessage(jobs.error, t('imports.previousLoadError'))}
            onRetry={() => void jobs.refetch()}
          />
        ) : (
          <>
            {job?.status === 'failed' ? (
              <View style={[styles.notice, { borderColor: theme.danger }]}>
                <AppText variant="label" style={{ color: theme.danger }}>
                  {t('imports.previousFailed', { service: IMPORT_SERVICES[job.source].name })}
                </AppText>
                <AppText variant="caption" muted>
                  {job.error ?? t('imports.previousFailedHint')}
                </AppText>
              </View>
            ) : job ? (
              <ImportSummary job={job} refreshing={polledJob.isFetching} />
            ) : null}

            {!active ? (
              <View style={styles.services}>
                <AppText variant="label">{t('imports.from')}</AppText>
                <View style={styles.chips}>
                  {ORDER.map((option) => (
                    <Chip
                      key={option}
                      label={IMPORT_SERVICES[option].name}
                      selected={source === option}
                      onPress={() => setSource(option)}
                    />
                  ))}
                </View>
              </View>
            ) : null}

            {active || !source ? null : source !== 'tvtime' ? (
              <FileImportForm key={source} source={source} onStarted={started} />
            ) : tvTimeDone ? (
              <AppText>{t('imports.tvTimeDone')}</AppText>
            ) : (
              <TvTimeImportForm onStarted={started} />
            )}
          </>
        )}
      </ScrollView>
    </SafeAreaView>
  );
}

function ImportSummary({ job, refreshing }: { job: ImportJob; refreshing: boolean }) {
  const theme = useTheme();
  const t = useT();
  const pending = job.status === 'pending' || job.status === 'running';
  const totals = job.totals;
  return (
    <View style={[styles.summary, { borderColor: theme.border, backgroundColor: theme.elevated }]}>
      <View style={styles.summaryHeading}>
        {pending ? (
          <ActivityIndicator color={theme.primary} />
        ) : (
          <CheckCircle2 color={theme.success} size={24} />
        )}
        <View style={styles.fileCopy}>
          <AppText variant="section">
            {pending ? t('imports.inProgress') : t('imports.complete', { service: IMPORT_SERVICES[job.source].name })}
          </AppText>
          <AppText variant="caption" muted>
            {pending ? t('imports.inProgressHint') : t('imports.completeHint')}
          </AppText>
        </View>
        {refreshing && pending ? <Loader2 color={theme.mutedText} size={18} /> : null}
      </View>
      {totals ? (
        <>
          <View style={styles.totals}>
            <Total label={t('imports.totalShows')} value={totals.shows} />
            <Total label={t('imports.totalMovies')} value={totals.movies} />
            <Total label={t('imports.totalEpisodes')} value={totals.episodes_linked} />
            <Total label={t('imports.totalWatchlist')} value={totals.watchlist} />
            <Total label={t('imports.totalRatings')} value={totals.ratings} />
            <Total label={t('imports.totalRewatches')} value={totals.rewatches} />
            <Total label={t('imports.totalDateOnly')} value={totals.episodes_date_only} />
            <Total label={t('imports.totalUnresolved')} value={totals.unresolved.length} />
            <Total label={t('imports.totalSkipped')} value={totals.skipped} />
          </View>
          {totals.unresolved.length ? (
            <AppText variant="caption" muted>
              {t('imports.couldNotMatch', {
                items: `${totals.unresolved.slice(0, 8).join(', ')}${
                  totals.unresolved.length > 8 ? '…' : ''
                }`,
              })}
            </AppText>
          ) : null}
        </>
      ) : null}
    </View>
  );
}

/** What the job has none of is what its service does not know about. */
function Total({ label, value }: { label: string; value?: number }) {
  if (!value) return null;
  return (
    <View style={styles.total}>
      <AppText variant="section">{value}</AppText>
      <AppText variant="caption" muted>{label}</AppText>
    </View>
  );
}

const styles = StyleSheet.create({
  safeArea: { flex: 1 },
  content: {
    width: '100%',
    maxWidth: 640,
    alignSelf: 'center',
    padding: spacing.xl,
    gap: spacing.xl,
  },
  intro: { gap: spacing.sm },
  heroIcon: {
    width: 58,
    height: 58,
    borderRadius: radius.lg,
    alignItems: 'center',
    justifyContent: 'center',
    marginBottom: spacing.sm,
  },
  notice: {
    borderWidth: 1,
    borderRadius: radius.md,
    padding: spacing.md,
    gap: spacing.xs,
  },
  fileCopy: { flex: 1, gap: 2 },
  summary: {
    borderWidth: 1,
    borderRadius: radius.lg,
    padding: spacing.lg,
    gap: spacing.lg,
  },
  summaryHeading: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.md,
  },
  totals: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: spacing.md,
  },
  total: {
    minWidth: '28%',
    flexGrow: 1,
    gap: 2,
  },
  services: { gap: spacing.sm },
  chips: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
});
