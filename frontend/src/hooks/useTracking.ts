import { useCallback, useEffect, useRef } from 'react';
import {
  keepPreviousData,
  useInfiniteQuery,
  useQuery,
  useMutation,
  useQueryClient,
} from '@tanstack/react-query';
import api from '@/lib/api';
import { localDateStamp, saveFile } from '@/lib/download';
import { useLocaleStore } from '@/store/locale';
import type {
  BulkWatchResponse,
  QuietResponse,
  SeasonWatchProgress,
  TrackingFacets,
  TrackingItem,
  TrackingStatus,
} from '@/types';

export interface TrackingLookupTarget {
  tmdb_id: number;
  media_type: 'movie' | 'tv';
}

const TRACKING_LOOKUP_BATCH_SIZE = 100;

function trackingLookupBatches(
  targets: readonly TrackingLookupTarget[],
): TrackingLookupTarget[][] {
  const unique = new Map<string, TrackingLookupTarget>();
  for (const target of targets) {
    if (!Number.isInteger(target.tmdb_id) || target.tmdb_id <= 0) continue;
    unique.set(`${target.media_type}:${target.tmdb_id}`, target);
  }

  const items = Array.from(unique.values());
  const batches: TrackingLookupTarget[][] = [];
  for (let offset = 0; offset < items.length; offset += TRACKING_LOOKUP_BATCH_SIZE) {
    batches.push(items.slice(offset, offset + TRACKING_LOOKUP_BATCH_SIZE));
  }
  return batches;
}

function invalidateTrackingState(
  queryClient: ReturnType<typeof useQueryClient>,
) {
  void Promise.all([
    queryClient.invalidateQueries({ queryKey: ['tracking'] }),
    queryClient.invalidateQueries({ queryKey: ['stats'] }),
    queryClient.invalidateQueries({ queryKey: ['activity'] }),
    queryClient.invalidateQueries({ queryKey: ['discovery'] }),
    queryClient.invalidateQueries({ queryKey: ['calendar'] }),
    // Moving a show to `completed` fills in the watch history for every aired
    // episode server-side, so the episode list and the progress bars go stale
    // on a plain status change too. These are keyed by show and only the one
    // on screen is active, so invalidating the whole family costs a single
    // refetch at most.
    queryClient.invalidateQueries({ queryKey: ['watched-episodes'] }),
    queryClient.invalidateQueries({ queryKey: ['show-watch-progress'] }),
    queryClient.invalidateQueries({ queryKey: ['history'] }),
  ]);
}

function invalidateEpisodeWatchState(
  queryClient: ReturnType<typeof useQueryClient>,
  tmdbId: number,
) {
  void queryClient.invalidateQueries({ queryKey: ['watched-episodes', tmdbId] });
  void queryClient.invalidateQueries({ queryKey: ['show-watch-progress', tmdbId] });
  void queryClient.invalidateQueries({ queryKey: ['history'] });
  void queryClient.invalidateQueries({ queryKey: ['tracking'] });
  void queryClient.invalidateQueries({ queryKey: ['stats'] });
  void queryClient.invalidateQueries({ queryKey: ['activity'] });
  void queryClient.invalidateQueries({ queryKey: ['discovery'] });
  void queryClient.invalidateQueries({ queryKey: ['calendar'] });
}

export type LibrarySort = 'updated' | 'added' | 'title' | 'rating' | 'release';

/** The library's filters, as the URL and the API both spell them. */
export interface LibraryFilters {
  status?: TrackingStatus;
  mediaType?: 'movie' | 'tv';
  /** A TMDB genre id, or `anime`. */
  genre?: string;
  favorite?: boolean;
  q?: string;
  sort?: LibrarySort;
}

function libraryParams(filters: LibraryFilters): Record<string, string> {
  const params: Record<string, string> = {};
  if (filters.status) params.status = filters.status;
  if (filters.mediaType) params.media_type = filters.mediaType;
  if (filters.genre) params.genre = filters.genre;
  if (filters.favorite) params.favorite = 'true';
  const q = filters.q?.trim();
  if (q) params.q = q;
  if (filters.sort && filters.sort !== 'updated') params.sort = filters.sort;
  return params;
}

export function useTrackingInfinite(filters: LibraryFilters = {}) {
  const params = libraryParams(filters);
  return useInfiniteQuery({
    queryKey: ['tracking', 'infinite', params],
    queryFn: async ({ pageParam }) => {
      const res = await api.get('/tracking', { params: { ...params, page: pageParam, limit: 100 } });
      return res.data as TrackingItem[];
    },
    initialPageParam: 1,
    getNextPageParam: (lastPage, pages) =>
      lastPage.length === 100 ? pages.length + 1 : undefined,
    // Keep the old list on screen while a new filter loads, instead of
    // flashing a spinner on every keystroke.
    placeholderData: keepPreviousData,
  });
}

/** Download the library as CSV, filtered and ordered as given. */
export function useExportLibrary() {
  return useMutation({
    mutationFn: async ({ filters, language }: { filters: LibraryFilters; language: string }) => {
      const res = await api.get<Blob>('/tracking/export', {
        params: { ...libraryParams(filters), language },
        responseType: 'blob',
      });
      saveFile(res.data, `vazute-library-${localDateStamp()}.csv`);
    },
  });
}

/** How many titles each choice of a filter would show, with the others as they
 *  are; see `tracking_facets` on the server. */
export function useTrackingFacets(filters: LibraryFilters, language: string) {
  const params = libraryParams(filters);
  delete params.sort;
  return useQuery({
    queryKey: ['tracking', 'facets', params, language],
    queryFn: async () => {
      const res = await api.get<TrackingFacets>('/tracking/facets', {
        params: { ...params, language },
      });
      return res.data;
    },
    placeholderData: keepPreviousData,
  });
}

export function useTrackingLookup(
  tmdbId: number | undefined,
  mediaType: string | undefined,
) {
  return useQuery<TrackingItem | null>({
    queryKey: ['tracking', 'lookup', mediaType, tmdbId],
    queryFn: async () => {
      const response = await api.post<TrackingItem[]>('/tracking/lookup', {
        items: [{ tmdb_id: tmdbId, media_type: mediaType }],
      });
      return response.data[0] ?? null;
    },
    enabled:
      typeof tmdbId === 'number'
      && tmdbId > 0
      && (mediaType === 'movie' || mediaType === 'tv'),
  });
}

export function useTrackingLookupBatch(
  targets: readonly TrackingLookupTarget[],
) {
  const batches = trackingLookupBatches(targets);
  const lookupKey = batches.flatMap((batch) =>
    batch.map((item) => `${item.media_type}:${item.tmdb_id}`),
  );

  return useQuery<TrackingItem[]>({
    queryKey: ['tracking', 'lookup', 'batch', lookupKey],
    queryFn: async () => {
      const responses = await Promise.all(
        batches.map((items) =>
          api.post<TrackingItem[]>('/tracking/lookup', { items }),
        ),
      );
      return responses.flatMap((response) => response.data);
    },
    enabled: batches.length > 0,
  });
}

export function useCreateTracking() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (data: {
      tmdb_id: number;
      media_type: 'movie' | 'tv';
      status: TrackingStatus;
    }) => {
      const res = await api.post<TrackingItem>('/tracking', data);
      return res.data;
    },
    onSuccess: () => invalidateTrackingState(qc),
  });
}

/** For panels that save many small answers in a row. What depends on the library
 *  is refreshed once, when the panel goes away, not after every tap. */
export function useManySaves() {
  const qc = useQueryClient();
  const saves = useRef<Promise<unknown>[]>([]);
  const refresh = useCallback(() => {
    const pending = saves.current;
    saves.current = [];
    if (pending.length > 0) {
      void Promise.allSettled(pending).then(() => invalidateTrackingState(qc));
    }
  }, [qc]);
  useEffect(() => refresh, [refresh]);
  const saving = useCallback(<T,>(save: Promise<T>) => {
    saves.current.push(save);
    return save;
  }, []);
  return { saving, refresh };
}

export async function markTitle(
  target: TrackingLookupTarget,
  as: 'seen' | 'want',
): Promise<TrackingItem> {
  const res = await api.post<TrackingItem>('/tracking', {
    ...target,
    ...(as === 'seen'
      ? { status: 'completed', seen_before: true }
      : { status: 'plan_to_watch' }),
  });
  return res.data;
}

/** Takes back `markTitle`, with everything it recorded. */
export async function unmarkTitle(id: string): Promise<void> {
  await api.delete(`/tracking/${id}`, { params: { forget: true } });
}

export function useQuietTitles() {
  const language = useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
  return useQuery<QuietResponse>({
    queryKey: ['tracking', 'quiet', language],
    queryFn: async () => {
      const res = await api.get('/tracking/quiet', { params: { language } });
      return res.data;
    },
  });
}

export type QuietAnswer = 'keep' | 'on_hold' | 'dropped';

export async function answerQuiet(id: string, answer: QuietAnswer): Promise<void> {
  if (answer === 'keep') await api.put(`/tracking/${id}/keep`);
  else await api.patch(`/tracking/${id}`, { status: answer });
}

/** Back to how it was, which includes being asked about. */
export async function takeBackQuiet(id: string, answer: QuietAnswer): Promise<void> {
  if (answer !== 'keep') await api.patch(`/tracking/${id}`, { status: 'watching' });
  await api.delete(`/tracking/${id}/keep`);
}

export function useUpdateTracking() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ id, ...data }: { id: string; status?: TrackingStatus; rating?: number | null; review?: string | null; is_favorite?: boolean }) => {
      const res = await api.patch(`/tracking/${id}`, data);
      return res.data;
    },
    onSuccess: (_, { rating }) => {
      invalidateTrackingState(qc);
      // The members' average is on the same page as the stars that moved it.
      if (rating !== undefined) void qc.invalidateQueries({ queryKey: ['community-rating'] });
    },
  });
}

export function useDeleteTracking() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (id: string) => {
      await api.delete(`/tracking/${id}`);
    },
    onSuccess: () => invalidateTrackingState(qc),
  });
}

export function useWatchedEpisodes(tmdbId: number | undefined, seasonNumber: number | null) {
  return useQuery<number[]>({
    queryKey: ['watched-episodes', tmdbId, seasonNumber],
    queryFn: async () => {
      const res = await api.get(
        `/history/tv/${tmdbId}/seasons/${seasonNumber}/episodes`
      );
      return res.data;
    },
    enabled: !!tmdbId && seasonNumber !== null && seasonNumber >= 0,
  });
}

export function useShowWatchProgress(tmdbId: number | undefined) {
  return useQuery<SeasonWatchProgress[]>({
    queryKey: ['show-watch-progress', tmdbId],
    queryFn: async () => {
      const res = await api.get(`/history/tv/${tmdbId}/progress`);
      return res.data;
    },
    enabled: !!tmdbId,
  });
}

export function useMarkEpisodeWatched() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({
      tmdbId,
      seasonNumber,
      episodeNumber,
    }: {
      tmdbId: number;
      seasonNumber: number;
      episodeNumber: number;
    }) => {
      const res = await api.post(
        `/history/tv/${tmdbId}/seasons/${seasonNumber}/episodes/${episodeNumber}/watched`
      );
      return res.data;
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}

/** Undo a watch. Mirrors useMarkEpisodeWatched, including the cache
 *  invalidation, so the episode list, the season progress and Up Next all
 *  settle on the same answer. */
export function useUnmarkEpisodeWatched() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({
      tmdbId,
      seasonNumber,
      episodeNumber,
    }: {
      tmdbId: number;
      seasonNumber: number;
      episodeNumber: number;
    }) => {
      const res = await api.delete<{ removed_count: number }>(
        `/history/tv/${tmdbId}/seasons/${seasonNumber}/episodes/${episodeNumber}/watched`,
      );
      return res.data;
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}

export function useMarkSeasonWatched() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({
      tmdbId,
      seasonNumber,
    }: {
      tmdbId: number;
      seasonNumber: number;
    }) => {
      const res = await api.post<BulkWatchResponse>(
        `/history/tv/${tmdbId}/seasons/${seasonNumber}/watched`,
      );
      return res.data;
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}

/** Record another viewing.
 *
 *  Separate from the "watched" mutations rather than a flag on them, because
 *  the two mean different things: "watched" is idempotent so a double tap costs
 *  nothing, and this one is additive by definition. One hook per level, the
 *  same three levels the interface offers.
 */
export function useRewatchSeason() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({
      tmdbId,
      seasonNumber,
    }: {
      tmdbId: number;
      seasonNumber: number;
    }) => {
      const res = await api.post<BulkWatchResponse>(
        `/history/tv/${tmdbId}/seasons/${seasonNumber}/rewatch`,
      );
      return res.data;
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}

export function useRewatchShow() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ tmdbId }: { tmdbId: number }) => {
      const res = await api.post<BulkWatchResponse>(`/history/tv/${tmdbId}/rewatch`);
      return res.data;
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}

export function useRewatchMovie() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ tmdbId }: { tmdbId: number }) => {
      const res = await api.post(`/history/movies/${tmdbId}/rewatch`);
      return res.data as { times_watched: number };
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}

export function useMarkEpisodesWatchedThrough() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({
      tmdbId,
      seasonNumber,
      episodeNumber,
    }: {
      tmdbId: number;
      seasonNumber: number;
      episodeNumber: number;
    }) => {
      const res = await api.post<BulkWatchResponse>(
        `/history/tv/${tmdbId}/seasons/${seasonNumber}/episodes/${episodeNumber}/watched-through`,
      );
      return res.data;
    },
    onSuccess: (_data, variables) => {
      invalidateEpisodeWatchState(qc, variables.tmdbId);
    },
  });
}
