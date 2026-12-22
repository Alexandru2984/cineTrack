import { Link, useParams, useSearchParams } from 'react-router';
import { useEpisodes, useMediaDetail, useSeasons } from '@/hooks/useMedia';
import {
  useCreateTracking,
  useMarkEpisodeWatched,
  useUnmarkEpisodeWatched,
  useMarkEpisodesWatchedThrough,
  useMarkSeasonWatched,
  useRewatchMovie,
  useRewatchSeason,
  useRewatchShow,
  useShowWatchProgress,
  useTrackingLookup,
  useWatchedEpisodes,
} from '@/hooks/useTracking';
import { LoadingSpinner } from '@/components/LoadingSpinner';
import { TitleCardButton } from '@/components/TitleCardButton';
import { TitleRating } from '@/components/TitleRating';
import { AddToListDialog } from '@/components/AddToListDialog';
import { WatchProviders } from '@/components/WatchProviders';
import { CommunityRating } from '@/components/CommunityRating';
import { usePageTitle } from '@/hooks/usePageTitle';
import { getPosterUrl, getBackdropUrl, formatDate, formatRuntime } from '@/lib/utils';
import { getApiErrorMessage } from '@/lib/api';
import { useT } from '@/hooks/useT';
import {
  Calendar,
  Check,
  CheckCheck,
  CheckCircle2,
  Clock,
  Loader2,
  ListPlus,
  Plus,
  RotateCcw,
  Star,
  X,
} from 'lucide-react';
import { useEffect, useState } from 'react';
import type {
  Episode,
  Media,
  Season,
  SeasonWatchProgress,
  TrackingStatus,
} from '@/types';

type Genre = NonNullable<Media['genres']>[number];
const TRACKING_ACTIONS = ['watching', 'plan_to_watch', 'completed'] as const;
type WatchConfirmation =
  | {
      kind: 'episode';
      episode: Episode;
      previousUnwatchedCount: number;
    }
  | {
      kind: 'season';
      season: Season;
      unwatchedCount: number;
    }
  // Unmarking is confirmed too, and for a different reason than marking: the
  // control sits in a scrollable list on touch, where a stray tap on a green
  // tick silently throws away a watch record.
  | {
      kind: 'unwatch';
      episode: Episode;
    };

function episodeCode(seasonNumber: number, episodeNumber: number): string {
  return `S${String(seasonNumber).padStart(2, '0')}E${String(episodeNumber).padStart(2, '0')}`;
}

function localDateKey(): string {
  const now = new Date();
  const month = String(now.getMonth() + 1).padStart(2, '0');
  const day = String(now.getDate()).padStart(2, '0');
  return `${now.getFullYear()}-${month}-${day}`;
}

export default function MediaDetail() {
  const t = useT();
  const { id } = useParams<{ id: string }>();
  const [searchParams] = useSearchParams();
  const type = searchParams.get('type') || 'movie';
  const { data: media, isLoading, isError, error } = useMediaDetail(id!, type);
  usePageTitle(media?.title);
  const [seasonSelection, setSeasonSelection] = useState<{
    mediaId: string;
    seasonNumber: number;
  } | null>(null);
  const { data: seasons = [] } = useSeasons(type === 'tv' ? id! : '');
  const explicitlySelectedSeason = seasonSelection && seasonSelection.mediaId === id
    ? seasonSelection.seasonNumber
    : null;
  const selectedSeason = explicitlySelectedSeason !== null
    && seasons.some((season) => season.season_number === explicitlySelectedSeason)
      ? explicitlySelectedSeason
      : seasons.find((season) => season.season_number > 0)?.season_number
        ?? seasons[0]?.season_number
        ?? null;
  const { data: episodes = [], isLoading: episodesLoading } = useEpisodes(
    type === 'tv' ? id! : '',
    selectedSeason
  );
  const { data: watchedEpisodes = [] } = useWatchedEpisodes(
    media?.tmdb_id,
    selectedSeason
  );
  const { data: showWatchProgress = [] } = useShowWatchProgress(media?.tmdb_id);
  const mediaType = media?.media_type ?? (type === 'tv' ? 'tv' : 'movie');
  const tracking = useTrackingLookup(media?.tmdb_id, mediaType);
  const createTracking = useCreateTracking();
  const markEpisodeWatched = useMarkEpisodeWatched();
  const unmarkEpisodeWatched = useUnmarkEpisodeWatched();
  const markSeasonWatched = useMarkSeasonWatched();
  const markEpisodesWatchedThrough = useMarkEpisodesWatchedThrough();
  const rewatchSeason = useRewatchSeason();
  const rewatchShow = useRewatchShow();
  const rewatchMovie = useRewatchMovie();

  // How many times this season has been seen all the way through. The server
  // computes it from the fewest plays any aired episode has, so one favourite
  // watched repeatedly does not speak for the season.
  const selectedSeasonPasses =
    showWatchProgress.find((entry) => entry.season_number === selectedSeason)
      ?.complete_passes ?? 0;
  const [statusSelection, setStatusSelection] = useState<{
    mediaKey: string;
    status: TrackingStatus;
  } | null>(null);
  const [watchConfirmation, setWatchConfirmation] = useState<WatchConfirmation | null>(null);
  const [listPickerOpen, setListPickerOpen] = useState(false);
  const [listFeedback, setListFeedback] = useState<string | null>(null);

  if (isLoading) return <LoadingSpinner />;
  // A failed request and a title that does not exist are different things, and
  // this said "not found" for both — telling somebody the film is missing when
  // their connection dropped, with nothing to retry.
  if (isError) {
    return (
      <div className="mx-auto flex min-h-[60dvh] max-w-xl flex-col items-center justify-center gap-4 px-4 text-center">
        <h1 className="text-xl font-semibold">{t('media.unavailable')}</h1>
        <p className="text-sm text-[hsl(var(--muted-foreground))]">
          {getApiErrorMessage(error, t('media.unavailableHint'))}
        </p>
      </div>
    );
  }
  if (!media) return <div className="text-center py-16">{t('media.notFound')}</div>;

  const mediaKey = `${mediaType}:${media.tmdb_id}`;
  const trackingStatus =
    statusSelection?.mediaKey === mediaKey
      ? statusSelection.status
      : tracking.data?.status ?? null;
  const genres: Genre[] = Array.isArray(media.genres) ? media.genres : [];
  const watchedEpisodeSet = new Set(watchedEpisodes);
  const progressBySeason = new Map<number, SeasonWatchProgress>(
    showWatchProgress.map((progress) => [progress.season_number, progress]),
  );
  const selectedSeasonData = seasons.find(
    (season) => season.season_number === selectedSeason,
  );
  const watchableEpisodes = episodes.filter(
    (episode) => episode.air_date === null || episode.air_date <= localDateKey(),
  );
  const selectedSeasonUnwatchedCount = watchableEpisodes.filter(
    (episode) => !watchedEpisodeSet.has(episode.episode_number),
  ).length;
  const bulkWatchPending = markSeasonWatched.isPending || markEpisodesWatchedThrough.isPending;
  const watchError = markEpisodeWatched.error
    ?? markSeasonWatched.error
    ?? markEpisodesWatchedThrough.error;

  const handleAddToList = (status: TrackingStatus) => {
    createTracking.mutate(
      {
        tmdb_id: media.tmdb_id,
        media_type: mediaType,
        status,
      },
      {
        onSuccess: () => setStatusSelection({ mediaKey, status }),
      },
    );
  };

  const previousUnwatchedCount = (episode: Episode): number => {
    const earlierSeasonCount = seasons
      .filter(
        (season) =>
          season.season_number > 0
          && selectedSeason !== null
          && season.season_number < selectedSeason,
      )
      .reduce((total, season) => {
        const progress = progressBySeason.get(season.season_number);
        const expected = progress?.episode_count
          ?? season.episode_count
          ?? progress?.available_episode_count
          ?? 0;
        return total + Math.max(0, expected - (progress?.watched_count ?? 0));
      }, 0);
    const earlierCurrentSeasonCount = episodes.filter(
      (candidate) =>
        candidate.episode_number < episode.episode_number
        && !watchedEpisodeSet.has(candidate.episode_number),
    ).length;
    return earlierSeasonCount + earlierCurrentSeasonCount;
  };

  const handleEpisodeUnwatch = (episode: Episode) => {
    setWatchConfirmation({ kind: 'unwatch', episode });
  };

  const handleEpisodeWatch = (episode: Episode) => {
    const previousCount = previousUnwatchedCount(episode);
    if (previousCount > 0) {
      setWatchConfirmation({
        kind: 'episode',
        episode,
        previousUnwatchedCount: previousCount,
      });
      return;
    }
    markEpisodeWatched.mutate({
      tmdbId: media.tmdb_id,
      seasonNumber: selectedSeason!,
      episodeNumber: episode.episode_number,
    });
  };

  const backdrop = getBackdropUrl(media.backdrop_path);

  return (
    <div>
      {/* Backdrop */}
      {backdrop && (
        <div className="relative h-64 md:h-96 overflow-hidden">
          <img src={backdrop} alt="" className="w-full h-full object-cover" />
          <div className="absolute inset-0 bg-gradient-to-t from-[hsl(var(--background))] to-transparent" />
        </div>
      )}

      <div className="mx-auto max-w-7xl px-4 py-8">
        <div className={`relative z-10 flex flex-col gap-8 md:flex-row ${backdrop ? '-mt-32' : ''}`}>
          {/* Poster */}
          <div className="shrink-0">
            <img
              src={getPosterUrl(media.poster_path, 'w342')}
              alt={media.title}
              className="w-48 md:w-64 rounded-lg shadow-lg"
            />
          </div>

          {/* Info */}
          <div className="flex-1 space-y-4">
            <h1 className="text-3xl md:text-4xl font-bold">{media.title}</h1>
            {media.original_title && media.original_title !== media.title && (
              <p className="text-[hsl(var(--muted-foreground))] italic">{media.original_title}</p>
            )}

            <div className="flex flex-wrap items-center gap-4 text-sm text-[hsl(var(--muted-foreground))]">
              {media.vote_average != null && (
                <span className="flex items-center gap-1">
                  <Star className="h-4 w-4 fill-yellow-400 text-yellow-400" />
                  {Number(media.vote_average).toFixed(1)}
                </span>
              )}
              {media.release_date && (
                <span className="flex items-center gap-1">
                  <Calendar className="h-4 w-4" />
                  {formatDate(media.release_date)}
                </span>
              )}
              {media.runtime_minutes && (
                <span className="flex items-center gap-1">
                  <Clock className="h-4 w-4" />
                  {formatRuntime(media.runtime_minutes)}
                </span>
              )}
              {media.status && (
                <span className="rounded-full border px-2 py-0.5 text-xs">{media.status}</span>
              )}
            </div>

            {/* Genres */}
            {genres.length > 0 && (
              <div className="flex flex-wrap gap-2">
                {genres.map((g) => (
                  <span key={g.id || g.name} className="rounded-full bg-[hsl(var(--secondary))] px-3 py-1 text-xs">
                    {g.name}
                  </span>
                ))}
              </div>
            )}

            {/* Add to list */}
            <div className="flex flex-wrap gap-2 pt-2">
              {TRACKING_ACTIONS.map((status) => (
                <button
                  key={status}
                  type="button"
                  onClick={() => handleAddToList(status)}
                  disabled={createTracking.isPending}
                  aria-pressed={trackingStatus === status}
                  className={`flex items-center gap-1 rounded-md px-4 py-2 text-sm font-medium transition-colors ${
                    trackingStatus === status
                      ? 'bg-[hsl(var(--primary))] text-[hsl(var(--primary-foreground))]'
                      : 'border border-[hsl(var(--border))] hover:bg-[hsl(var(--secondary))]'
                  }`}
                >
                  <Plus className="h-4 w-4" />
                  {t(`status.${status}`)}
                </button>
              ))}
              <button
                type="button"
                onClick={() => {
                  setListFeedback(null);
                  setListPickerOpen(true);
                }}
                className="flex items-center gap-2 rounded-md border border-[hsl(var(--border))] px-4 py-2 text-sm font-medium transition-colors hover:bg-[hsl(var(--secondary))]"
              >
                <ListPlus className="h-4 w-4" aria-hidden="true" />
                {t('media.customList')}
              </button>
              {/* Offered once the title is finished, which is the only point at
                  which seeing it again is a thing somebody can mean. For a
                  series it records another viewing of every aired episode; for
                  a film, one more viewing of the film. */}
              {trackingStatus === 'completed' ? (
                <button
                  type="button"
                  disabled={rewatchShow.isPending || rewatchMovie.isPending}
                  onClick={() =>
                    mediaType === 'tv'
                      ? rewatchShow.mutate({ tmdbId: media.tmdb_id })
                      : rewatchMovie.mutate({ tmdbId: media.tmdb_id })
                  }
                  className="flex items-center gap-2 rounded-md border border-[hsl(var(--border))] px-4 py-2 text-sm font-medium transition-colors hover:bg-[hsl(var(--secondary))] disabled:opacity-60"
                >
                  {rewatchShow.isPending || rewatchMovie.isPending ? (
                    <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
                  ) : (
                    <RotateCcw className="h-4 w-4" aria-hidden="true" />
                  )}
                  {mediaType === 'tv' ? t('media.rewatchShow') : t('media.rewatchMovie')}
                </button>
              ) : null}
              <TitleCardButton
                path={String(media.tmdb_id)}
                type={mediaType}
                says={`${trackingStatus}:${tracking.data?.rating}`}
                name={String(media.tmdb_id)}
              />
            </div>
            {tracking.data && (trackingStatus === 'completed' || tracking.data.rating !== null) && (
              <TitleRating
                key={tracking.data.id}
                trackingId={tracking.data.id}
                rating={tracking.data.rating}
              />
            )}
            {listFeedback ? (
              <p className="text-sm text-emerald-600 dark:text-emerald-400" role="status">
                {listFeedback}
              </p>
            ) : null}
            {createTracking.error && (
              <p className="text-sm text-[hsl(var(--destructive))]">
                {getApiErrorMessage(createTracking.error, t('media.listUpdateError'))}
              </p>
            )}

            {/* Overview */}
            {media.overview && (
              <div>
                <h2 className="text-lg font-semibold mb-2">{t('media.overview')}</h2>
                <p className="text-[hsl(var(--muted-foreground))] leading-relaxed">{media.overview}</p>
              </div>
            )}
          </div>
        </div>

        {/* Community rating (Văzute members' own scores, aggregated) */}
        <CommunityRating mediaId={id!} mediaType={media.media_type || type} />

        {/* Where to watch (JustWatch via TMDB) */}
        <WatchProviders tmdbId={media.tmdb_id} mediaType={media.media_type || type} />

        {/* Seasons */}
        {type === 'tv' && seasons.length > 0 && (
          <section className="mt-10">
            <h2 className="text-2xl font-bold mb-4">{t('media.seasons')}</h2>
            <div className="flex gap-2 overflow-x-auto border-b border-[hsl(var(--border))] pb-3" role="tablist">
              {seasons.map((season) => {
                const progress = progressBySeason.get(season.season_number);
                const total = progress?.episode_count ?? season.episode_count;
                return (
                  <button
                    key={season.id}
                    type="button"
                    role="tab"
                    aria-selected={selectedSeason === season.season_number}
                    onClick={() => setSeasonSelection({
                      mediaId: id!,
                      seasonNumber: season.season_number,
                    })}
                    className={`min-h-10 shrink-0 rounded-md px-3 text-sm font-medium transition-colors ${
                      selectedSeason === season.season_number
                        ? 'bg-[hsl(var(--primary))] text-[hsl(var(--primary-foreground))]'
                        : 'border border-[hsl(var(--border))] hover:bg-[hsl(var(--secondary))]'
                    }`}
                  >
                    {season.season_number === 0
                      ? t('media.specials')
                      : t('media.seasonN', { number: season.season_number })}
                    {total != null && (
                      <span className="ml-2 opacity-70">
                        {progress ? `${progress.watched_count}/${total}` : total}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>

            <div className="mt-5">
              {episodesLoading ? (
                <LoadingSpinner />
              ) : episodes.length === 0 ? (
                <p className="py-8 text-[hsl(var(--muted-foreground))]">{t('media.noEpisodes')}</p>
              ) : (
                <>
                  <div className="mb-2 flex min-h-10 flex-wrap items-center justify-between gap-2 border-b border-[hsl(var(--border))] pb-2">
                    <p className="text-sm text-[hsl(var(--muted-foreground))]">
                      {t('media.watchedOfTotal', {
                        watched: watchedEpisodeSet.size,
                        total: episodes.length,
                      })}
                      {selectedSeasonPasses > 1 ? (
                        <span className="ml-2">
                          · {t('media.seasonPasses', { count: selectedSeasonPasses })}
                        </span>
                      ) : null}
                    </p>
                    {/* A finished season used to end in a disabled button
                        saying so. That is the moment somebody is most likely to
                        want the other thing, so it becomes the offer to see it
                        again rather than a dead control. */}
                    {selectedSeasonUnwatchedCount === 0 ? (
                      <button
                        type="button"
                        disabled={bulkWatchPending || rewatchSeason.isPending}
                        onClick={() =>
                          rewatchSeason.mutate({
                            tmdbId: media.tmdb_id,
                            seasonNumber: selectedSeason,
                          })
                        }
                        className="flex h-9 items-center gap-2 rounded-md border border-[hsl(var(--border))] px-3 text-sm font-medium hover:border-emerald-600 hover:text-emerald-600 disabled:cursor-default disabled:opacity-60"
                      >
                        {rewatchSeason.isPending ? (
                          <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
                        ) : (
                          <RotateCcw className="h-4 w-4" aria-hidden="true" />
                        )}
                        {t('media.rewatchSeason')}
                      </button>
                    ) : (
                      <button
                        type="button"
                        disabled={bulkWatchPending}
                        onClick={() => {
                          if (selectedSeasonData) {
                            setWatchConfirmation({
                              kind: 'season',
                              season: selectedSeasonData,
                              unwatchedCount: selectedSeasonUnwatchedCount,
                            });
                          }
                        }}
                        className="flex h-9 items-center gap-2 rounded-md border border-[hsl(var(--border))] px-3 text-sm font-medium hover:border-emerald-600 hover:text-emerald-600 disabled:cursor-default disabled:opacity-60"
                      >
                        {bulkWatchPending ? (
                          <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />
                        ) : (
                          <CheckCheck className="h-4 w-4" aria-hidden="true" />
                        )}
                        {t('media.markSeasonWatched')}
                      </button>
                    )}
                  </div>
                  <div className="divide-y divide-[hsl(var(--border))]">
                    {episodes.map((episode) => {
                      const watched = watchedEpisodeSet.has(episode.episode_number);
                      return (
                        <div key={episode.id} className="flex min-h-24 items-start gap-3 py-4 sm:gap-4">
                          <div className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md bg-[hsl(var(--secondary))] text-sm font-semibold">
                            {episode.episode_number}
                          </div>
                          <div className="min-w-0 flex-1">
                            <Link
                              to={`/episodes/${episode.id}`}
                              className="font-medium hover:text-[hsl(var(--primary))]"
                            >
                              {episode.name || t('media.episodeN', { number: episode.episode_number })}
                            </Link>
                            <div className="mt-1 flex flex-wrap gap-x-3 text-xs text-[hsl(var(--muted-foreground))]">
                              {episode.air_date && <span>{formatDate(episode.air_date)}</span>}
                              {episode.runtime_minutes != null && <span>{formatRuntime(episode.runtime_minutes)}</span>}
                            </div>
                            {episode.overview && (
                              <p className="mt-2 line-clamp-2 text-sm leading-relaxed text-[hsl(var(--muted-foreground))]">
                                {episode.overview}
                              </p>
                            )}
                          </div>
                          <button
                            type="button"
                            // A real toggle. This used to be `disabled` once
                            // watched, which made marking a one-way action:
                            // there was no way back from a mistap anywhere in
                            // the web client.
                            aria-pressed={watched}
                            title={watched ? t('media.unmarkWatched') : t('media.markWatched')}
                            disabled={
                              markEpisodeWatched.isPending
                              || unmarkEpisodeWatched.isPending
                              || bulkWatchPending
                            }
                            onClick={() =>
                              watched
                                ? handleEpisodeUnwatch(episode)
                                : handleEpisodeWatch(episode)
                            }
                            className={`flex h-9 w-9 shrink-0 items-center justify-center rounded-md border transition-colors sm:w-32 sm:gap-2 ${
                              watched
                                ? 'border-emerald-600 text-emerald-600 hover:border-[hsl(var(--destructive))] hover:text-[hsl(var(--destructive))]'
                                : 'border-[hsl(var(--border))] hover:border-[hsl(var(--primary))] hover:text-[hsl(var(--primary))]'
                            } disabled:cursor-default disabled:opacity-70`}
                          >
                            {watched ? <CheckCircle2 className="h-4 w-4" /> : <Check className="h-4 w-4" />}
                            <span className="hidden text-sm sm:inline">{watched ? t('media.watched') : t('media.markWatched')}</span>
                          </button>
                        </div>
                      );
                    })}
                  </div>
                </>
              )}
              {watchError && (
                <p className="mt-3 text-sm text-[hsl(var(--destructive))]">
                  {getApiErrorMessage(watchError, t('media.episodesUpdateError'))}
                </p>
              )}
            </div>
          </section>
        )}
      </div>
      {watchConfirmation && selectedSeason !== null && (
        <WatchConfirmationDialog
          confirmation={watchConfirmation}
          seasonNumber={selectedSeason}
          pending={
            markEpisodeWatched.isPending
            || unmarkEpisodeWatched.isPending
            || bulkWatchPending
          }
          onClose={() => setWatchConfirmation(null)}
          onOnlyEpisode={() => {
            if (watchConfirmation.kind !== 'episode') return;
            markEpisodeWatched.mutate(
              {
                tmdbId: media.tmdb_id,
                seasonNumber: selectedSeason,
                episodeNumber: watchConfirmation.episode.episode_number,
              },
              { onSuccess: () => setWatchConfirmation(null) },
            );
          }}
          onEpisodeAndPrevious={() => {
            if (watchConfirmation.kind !== 'episode') return;
            markEpisodesWatchedThrough.mutate(
              {
                tmdbId: media.tmdb_id,
                seasonNumber: selectedSeason,
                episodeNumber: watchConfirmation.episode.episode_number,
              },
              { onSuccess: () => setWatchConfirmation(null) },
            );
          }}
          onUnwatch={() => {
            if (watchConfirmation.kind !== 'unwatch') return;
            unmarkEpisodeWatched.mutate(
              {
                tmdbId: media.tmdb_id,
                seasonNumber: selectedSeason,
                episodeNumber: watchConfirmation.episode.episode_number,
              },
              { onSuccess: () => setWatchConfirmation(null) },
            );
          }}
          onSeason={() => {
            if (watchConfirmation.kind !== 'season') return;
            markSeasonWatched.mutate(
              {
                tmdbId: media.tmdb_id,
                seasonNumber: watchConfirmation.season.season_number,
              },
              { onSuccess: () => setWatchConfirmation(null) },
            );
          }}
        />
      )}
      {listPickerOpen ? (
        <AddToListDialog
          mediaId={media.id}
          title={media.title}
          onClose={() => setListPickerOpen(false)}
          onAdded={(listName) => {
            setListFeedback(t('media.addedToList', { name: listName }));
            setListPickerOpen(false);
          }}
        />
      ) : null}
    </div>
  );
}

function WatchConfirmationDialog({
  confirmation,
  seasonNumber,
  pending,
  onClose,
  onOnlyEpisode,
  onEpisodeAndPrevious,
  onSeason,
  onUnwatch,
}: {
  confirmation: WatchConfirmation;
  seasonNumber: number;
  pending: boolean;
  onClose: () => void;
  onOnlyEpisode: () => void;
  onEpisodeAndPrevious: () => void;
  onSeason: () => void;
  onUnwatch: () => void;
}) {
  const t = useT();
  useEffect(() => {
    const previousOverflow = document.body.style.overflow;
    document.body.style.overflow = 'hidden';
    return () => {
      document.body.style.overflow = previousOverflow;
    };
  }, []);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'Escape' && !pending) onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose, pending]);

  const episodeLabel = confirmation.kind === 'episode' || confirmation.kind === 'unwatch'
    ? episodeCode(seasonNumber, confirmation.episode.episode_number)
    : null;

  return (
    <div
      className="fixed inset-0 z-[80] flex items-end justify-center bg-black/60 p-0 sm:items-center sm:p-4"
      onMouseDown={(event) => {
        if (event.target === event.currentTarget && !pending) onClose();
      }}
    >
      <section
        role="dialog"
        aria-modal="true"
        aria-labelledby="watch-confirmation-title"
        className="w-full max-w-md rounded-t-lg border border-[hsl(var(--border))] bg-[hsl(var(--background))] p-5 shadow-2xl sm:rounded-lg"
      >
        <div className="flex items-start justify-between gap-4">
          <div>
            <h2 id="watch-confirmation-title" className="text-lg font-semibold">
              {confirmation.kind === 'unwatch'
                ? t('media.unmarkCodeWatched', { code: episodeLabel ?? '' })
                : confirmation.kind === 'episode'
                ? t('media.markCodeWatched', { code: episodeLabel ?? '' })
                : t('media.markSeasonNameWatched', {
                    name:
                      confirmation.season.name
                      || t('media.seasonN', { number: confirmation.season.season_number }),
                  })}
            </h2>
            <p className="mt-2 text-sm leading-relaxed text-[hsl(var(--muted-foreground))]">
              {confirmation.kind === 'unwatch'
                ? t('media.unmarkHint')
                : confirmation.kind === 'episode'
                ? confirmation.previousUnwatchedCount === 1
                  ? t('media.earlierUnwatchedOne')
                  : t('media.earlierUnwatchedMany', { count: confirmation.previousUnwatchedCount })
                : confirmation.unwatchedCount === 1
                  ? t('media.availableEpisodesOne')
                  : t('media.availableEpisodesMany', { count: confirmation.unwatchedCount })}
            </p>
          </div>
          <button
            type="button"
            title={t('common.close')}
            aria-label={t('common.close')}
            disabled={pending}
            onClick={onClose}
            className="flex h-9 w-9 shrink-0 items-center justify-center rounded-md hover:bg-[hsl(var(--accent))] disabled:opacity-50"
          >
            <X className="h-4 w-4" aria-hidden="true" />
          </button>
        </div>

        <div className="mt-5 flex flex-col-reverse gap-2 sm:flex-row sm:justify-end">
          <button
            type="button"
            disabled={pending}
            onClick={onClose}
            className="h-10 rounded-md border border-[hsl(var(--border))] px-4 text-sm font-medium hover:bg-[hsl(var(--accent))] disabled:opacity-50"
          >
            {t('common.cancel')}
          </button>
          {confirmation.kind === 'unwatch' ? (
            <button
              type="button"
              autoFocus
              disabled={pending}
              onClick={onUnwatch}
              className="h-10 rounded-md bg-[hsl(var(--destructive))] px-4 text-sm font-semibold text-[hsl(var(--destructive-foreground))] hover:opacity-90 disabled:opacity-50"
            >
              {t('media.unmarkWatched')}
            </button>
          ) : confirmation.kind === 'episode' ? (
            <>
              <button
                type="button"
                autoFocus
                disabled={pending}
                onClick={onOnlyEpisode}
                className="h-10 rounded-md border border-[hsl(var(--border))] px-4 text-sm font-medium hover:bg-[hsl(var(--accent))] disabled:opacity-50"
              >
                {t('media.onlyThisEpisode')}
              </button>
              <button
                type="button"
                disabled={pending}
                onClick={onEpisodeAndPrevious}
                className="flex h-10 items-center justify-center gap-2 rounded-md bg-emerald-700 px-4 text-sm font-semibold text-white hover:bg-emerald-800 disabled:opacity-50"
              >
                {pending && <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />}
                {t('media.thisAndPrevious')}
              </button>
            </>
          ) : (
            <button
              type="button"
              autoFocus
              disabled={pending}
              onClick={onSeason}
              className="flex h-10 items-center justify-center gap-2 rounded-md bg-emerald-700 px-4 text-sm font-semibold text-white hover:bg-emerald-800 disabled:opacity-50"
            >
              {pending && <Loader2 className="h-4 w-4 animate-spin" aria-hidden="true" />}
              {t('media.markSeason')}
            </button>
          )}
        </div>
      </section>
    </div>
  );
}
