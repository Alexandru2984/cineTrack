import { useEffect, useId, useRef, useState } from 'react';
import { useQueryClient } from '@tanstack/react-query';
import { CheckCircle2, DownloadCloud, ExternalLink, Loader2, UploadCloud } from 'lucide-react';

import {
  useImportJob,
  useImportJobs,
  useStartFileImport,
  useStartImport,
} from '@/hooks/useImport';
import { useT } from '@/hooks/useT';
import { getApiErrorMessage } from '@/lib/api';
import type { ImportJob, ImportSource } from '@/types';

/** `exportPage` is where the service hands out the file. */
const SERVICES: Record<ImportSource, { name: string; exportPage?: string; accept?: string }> = {
  letterboxd: {
    name: 'Letterboxd',
    exportPage: 'https://letterboxd.com/settings/data/',
    accept: '.zip,.csv',
  },
  imdb: { name: 'IMDb', exportPage: 'https://www.imdb.com/exports/', accept: '.csv' },
  myanimelist: {
    name: 'MyAnimeList',
    exportPage: 'https://myanimelist.net/panel.php?go=export',
    accept: '.gz,.xml',
  },
  tvtime: { name: 'TV Time' },
};
const ORDER = ['letterboxd', 'imdb', 'myanimelist', 'tvtime'] as const;

const isActive = (job?: ImportJob | null) =>
  job?.status === 'pending' || job?.status === 'running';

function ImportSummary({ job }: { job: ImportJob }) {
  const t = useT();
  if (job.status === 'failed') {
    return (
      <p className="mt-3 text-sm text-[hsl(var(--destructive))]">
        {t('import.importFailed', {
          service: SERVICES[job.source].name,
          error: job.error ?? t('import.unknownError'),
        })}
      </p>
    );
  }
  if (job.status === 'pending' || job.status === 'running') {
    const totals = job.totals;
    return (
      <div className="mt-3 flex items-center gap-2 text-sm text-[hsl(var(--muted-foreground))]">
        <Loader2 className="h-4 w-4 shrink-0 animate-spin" aria-hidden="true" />
        <span>
          {t('import.importing')}{' '}
          {totals &&
            t('import.importProgress', {
              shows: totals.shows,
              movies: totals.movies,
              episodes: totals.episodes_linked,
            })}
        </span>
      </div>
    );
  }
  // completed
  const totals = job.totals;
  return (
    <div className="mt-3 rounded-md border border-[hsl(var(--border))] bg-[hsl(var(--accent))]/40 p-4">
      <p className="flex items-center gap-2 text-sm font-medium text-emerald-700 dark:text-emerald-400">
        <CheckCircle2 className="h-4 w-4 shrink-0" /> {t('import.importComplete', { service: SERVICES[job.source].name })}
      </p>
      {totals && (
        <ul className="mt-2 grid grid-cols-2 gap-x-4 gap-y-1 text-sm text-[hsl(var(--muted-foreground))] sm:grid-cols-3">
          <li>{t('import.countShows', { count: totals.shows })}</li>
          <li>{t('import.countMovies', { count: totals.movies })}</li>
          <li>{t('import.countEpisodes', { count: totals.episodes_linked })}</li>
          {!!totals.watchlist && <li>{t('import.countWatchlist', { count: totals.watchlist })}</li>}
          {!!totals.ratings && <li>{t('import.countRatings', { count: totals.ratings })}</li>}
          {totals.rewatches > 0 && <li>{t('import.countRewatches', { count: totals.rewatches })}</li>}
          {totals.episodes_date_only > 0 && <li>{t('import.countDateOnly', { count: totals.episodes_date_only })}</li>}
          {totals.unresolved.length > 0 && <li>{t('import.countUnresolved', { count: totals.unresolved.length })}</li>}
          {!!totals.skipped && <li>{t('import.countSkipped', { count: totals.skipped })}</li>}
        </ul>
      )}
      {totals && totals.unresolved.length > 0 && (
        <p className="mt-2 text-xs text-[hsl(var(--muted-foreground))]">
          {t('import.couldntMatch', {
            list: totals.unresolved.slice(0, 8).join(', ') + (totals.unresolved.length > 8 ? '…' : ''),
          })}
        </p>
      )}
    </div>
  );
}

function FileForm({
  source,
  onStarted,
}: {
  source: Exclude<ImportSource, 'tvtime'>;
  onStarted: (jobId: string) => void;
}) {
  const t = useT();
  const inputId = useId();
  const startImport = useStartFileImport();
  const [files, setFiles] = useState<File[]>([]);
  const { name, exportPage, accept } = SERVICES[source];

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        startImport.mutate(files, { onSuccess: (data) => onStarted(data.job_id) });
      }}
      className="mt-4 max-w-md space-y-4"
    >
      <ol className="list-decimal space-y-2 pl-5 text-sm">
        <li>
          <a
            href={exportPage}
            target="_blank"
            rel="noreferrer"
            className="font-medium text-[hsl(var(--primary))] underline underline-offset-2"
          >
            {t('import.openExport', { service: name })}
            <ExternalLink className="ml-1 inline h-3.5 w-3.5" aria-hidden="true" />
          </a>
        </li>
        <li>{t(`import.steps_${source}`)}</li>
        <li>
          <label htmlFor={inputId}>{t(`import.choose_${source}`)}</label>
          <input
            id={inputId}
            type="file"
            accept={accept}
            multiple={source !== 'myanimelist'}
            onChange={(event) => setFiles([...(event.target.files ?? [])])}
            className="mt-2 block w-full text-sm file:mr-3 file:rounded-md file:border-0 file:bg-[hsl(var(--secondary))] file:px-3 file:py-1.5 file:text-sm file:font-medium hover:file:opacity-90"
          />
        </li>
      </ol>
      <p className="text-sm text-[hsl(var(--muted-foreground))]">{t(`import.brings_${source}`)}</p>
      <p className="text-xs text-[hsl(var(--muted-foreground))]">
        {t('import.nothingReplaced')} {t('import.importBackground')}
      </p>
      <p role="alert" className="text-sm text-[hsl(var(--destructive))] empty:hidden">
        {startImport.error &&
          getApiErrorMessage(startImport.error, t('import.importStartError'))}
      </p>
      <StartButton pending={startImport.isPending} disabled={files.length === 0} />
    </form>
  );
}

function StartButton({ pending, disabled }: { pending: boolean; disabled: boolean }) {
  const t = useT();
  return (
    <button
      type="submit"
      disabled={pending || disabled}
      className="flex items-center gap-2 rounded-md bg-[hsl(var(--primary))] px-4 py-2 text-sm font-medium text-[hsl(var(--primary-foreground))] hover:opacity-90 disabled:opacity-50"
    >
      {pending ? <Loader2 className="h-4 w-4 animate-spin" /> : <UploadCloud className="h-4 w-4" />}
      {t('import.startImport')}
    </button>
  );
}

function TvTimeForm({ onStarted }: { onStarted: (jobId: string) => void }) {
  const t = useT();
  const startImport = useStartImport();
  const [shows, setShows] = useState<File | null>(null);
  const [movies, setMovies] = useState<File | null>(null);
  const [rewatches, setRewatches] = useState<File | null>(null);
  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    startImport.mutate(
      { shows, movies, rewatches },
      { onSuccess: (data) => onStarted(data.job_id) },
    );
  };

  return (
    <>
      <p className="mt-4 text-sm text-[hsl(var(--muted-foreground))]">
        {t('import.importIntroPre')} <code>shows.json</code> {t('import.andConnector')}{' '}
        <code>movies.json</code>
        {t('import.importIntroPost')}
      </p>
      <form onSubmit={handleSubmit} className="mt-4 space-y-4 max-w-md">
        <div>
          <label htmlFor="import-shows" className="block text-sm font-medium mb-1">
            shows.json <span className="text-[hsl(var(--muted-foreground))]">{t('import.required')}</span>
          </label>
          <input
            id="import-shows"
            type="file"
            accept=".json,application/json"
            onChange={(e) => setShows(e.target.files?.[0] ?? null)}
            className="block w-full text-sm file:mr-3 file:rounded-md file:border-0 file:bg-[hsl(var(--primary))] file:px-3 file:py-1.5 file:text-sm file:font-medium file:text-[hsl(var(--primary-foreground))] hover:file:opacity-90"
          />
        </div>
        <div>
          <label htmlFor="import-movies" className="block text-sm font-medium mb-1">
            movies.json <span className="text-[hsl(var(--muted-foreground))]">{t('import.optional')}</span>
          </label>
          <input
            id="import-movies"
            type="file"
            accept=".json,application/json"
            onChange={(e) => setMovies(e.target.files?.[0] ?? null)}
            className="block w-full text-sm file:mr-3 file:rounded-md file:border-0 file:bg-[hsl(var(--secondary))] file:px-3 file:py-1.5 file:text-sm file:font-medium hover:file:opacity-90"
          />
        </div>
        <div>
          <label htmlFor="import-rewatches" className="block text-sm font-medium mb-1">
            rewatched_episode.csv{' '}
            <span className="text-[hsl(var(--muted-foreground))]">{t('import.rewatchesOptional')}</span>
          </label>
          <input
            id="import-rewatches"
            type="file"
            accept=".csv,text/csv"
            onChange={(e) => setRewatches(e.target.files?.[0] ?? null)}
            className="block w-full text-sm file:mr-3 file:rounded-md file:border-0 file:bg-[hsl(var(--secondary))] file:px-3 file:py-1.5 file:text-sm file:font-medium hover:file:opacity-90"
          />
        </div>

        {startImport.error && (
          <p className="text-sm text-[hsl(var(--destructive))]">
            {getApiErrorMessage(startImport.error, t('import.importStartError'))}
          </p>
        )}
        <p className="text-xs text-[hsl(var(--muted-foreground))]">
          {t('import.importBackground')}
        </p>

        <button
          type="submit"
          disabled={startImport.isPending || !shows}
          className="flex items-center gap-2 rounded-md bg-[hsl(var(--primary))] px-4 py-2 text-sm font-medium text-[hsl(var(--primary-foreground))] hover:opacity-90 disabled:opacity-50"
        >
          {startImport.isPending ? (
            <Loader2 className="h-4 w-4 animate-spin" />
          ) : (
            <UploadCloud className="h-4 w-4" />
          )}
          {t('import.startImport')}
        </button>
      </form>
    </>
  );
}

export function ImportCard() {
  const t = useT();
  const queryClient = useQueryClient();
  const { data: jobs } = useImportJobs();
  const [source, setSource] = useState<ImportSource | null>(null);
  const [startedJobId, setStartedJobId] = useState<string | null>(null);

  const latest = jobs?.[0] ?? null;
  const { data: polledJob } = useImportJob(startedJobId ?? (isActive(latest) ? latest!.id : null));
  const job = polledJob ?? latest;
  const active = isActive(job);
  // TV Time's is the one import that cannot be repeated.
  const tvTimeDone =
    (job?.source === 'tvtime' && job.status === 'completed') ||
    !!jobs?.some((other) => other.source === 'tvtime' && other.status === 'completed');

  // What the import wrote is on every other page. One that was already finished
  // when this page opened changed nothing since.
  const watched = useRef<string | null>(null);
  useEffect(() => {
    if (active) watched.current = job!.id;
    else if (job && watched.current === job.id) {
      watched.current = null;
      void queryClient.invalidateQueries();
    }
  }, [active, job, queryClient]);

  const start = (jobId: string) => {
    watched.current = jobId;
    setStartedJobId(jobId);
    setSource(null);
  };

  return (
    <section
      id="import"
      tabIndex={-1}
      className="scroll-mt-20 rounded-lg border border-[hsl(var(--border))] p-6 focus:outline-none focus-visible:ring-2 focus-visible:ring-[hsl(var(--ring))]"
    >
      <h2 className="flex items-center gap-2 text-lg font-semibold">
        <DownloadCloud className="h-5 w-5 shrink-0 text-[hsl(var(--primary))]" /> {t('import.title')}
      </h2>
      <p className="mt-1 text-sm text-[hsl(var(--muted-foreground))]">{t('import.intro')}</p>

      <div aria-live="polite">{job && <ImportSummary job={job} />}</div>

      {!active && (
        <fieldset className="mt-4">
          <legend className="text-sm font-medium">{t('import.from')}</legend>
          <div className="mt-2 flex flex-wrap gap-2">
            {ORDER.map((option) => (
              <button
                key={option}
                type="button"
                aria-pressed={source === option}
                onClick={() => setSource(option)}
                className="min-h-10 rounded-full border border-[hsl(var(--border))] px-4 text-sm font-medium hover:bg-[hsl(var(--accent))] aria-pressed:border-[hsl(var(--primary))] aria-pressed:bg-[hsl(var(--primary))] aria-pressed:text-[hsl(var(--primary-foreground))]"
              >
                {SERVICES[option].name}
              </button>
            ))}
          </div>
        </fieldset>
      )}

      {active || !source ? null : source !== 'tvtime' ? (
        <FileForm key={source} source={source} onStarted={start} />
      ) : tvTimeDone ? (
        <p className="mt-4 text-sm">{t('import.tvTimeDone')}</p>
      ) : (
        <TvTimeForm onStarted={start} />
      )}
    </section>
  );
}
