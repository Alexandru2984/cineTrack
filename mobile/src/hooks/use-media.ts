import { keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { useLocales } from 'expo-localization';

import { apiRequest } from '@/lib/api';
import { withQuery } from '@/lib/http';
import { localeTag } from '@/lib/i18n';
import { mediaLanguageFromLocales } from '@/lib/locale';
import type {
  EpisodeReaction,
  DiscoveryResponse,
  Episode,
  EpisodeDetail,
  Media,
  MediaType,
  Season,
  TmdbSearchResponse,
  TmdbSearchResult,
  TonightResponse,
} from '@/types';
import { fetchCommunityRating } from '@/lib/community-rating';
import { fetchWatchProviders } from '@/lib/watch-providers';
import { useLocaleStore } from '@/store/locale';

export function usePreferredLanguage() {
  return mediaLanguageFromLocales(useLocales());
}

export function useMediaSearch(query: string, type?: MediaType) {
  const language = usePreferredLanguage();
  return useInfiniteQuery({
    queryKey: ['media-search', query, type, language],
    queryFn: ({ pageParam }) =>
      apiRequest<TmdbSearchResponse>(
        withQuery('/media/search', {
          q: query,
          page: pageParam,
          language,
          type,
        }),
      ),
    initialPageParam: 1,
    getNextPageParam: (lastPage) =>
      lastPage.page < Math.min(lastPage.total_pages, 500) ? lastPage.page + 1 : undefined,
    enabled: query.length >= 2,
  });
}

export function useDiscovery() {
  const language = usePreferredLanguage();
  return useQuery({
    queryKey: ['discovery', language],
    queryFn: () =>
      apiRequest<DiscoveryResponse>(
        withQuery('/media/discovery', { language }),
      ),
    staleTime: 10 * 60 * 1000,
  });
}

/** Tell the recommender a suggestion was wrong.
 *
 *  Invalidates discovery so the shelf refills without the dismissed title. The
 *  backend is idempotent, so a double tap while the shelf is refreshing is not
 *  an error. */
export function useDismissRecommendation() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (item: { tmdb_id: number; media_type: string; restore?: boolean }) => {
      const type = item.media_type === 'tv' ? 'tv' : 'movie';
      return apiRequest<void>(`/media/discovery/dismiss/${type}/${item.tmdb_id}`, {
        method: item.restore ? 'DELETE' : 'POST',
      });
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['discovery'] });
    },
  });
}

/** Under `discovery`, because everything that changes a member's library or
 *  history already invalidates that key, and this answers from both. */
export function useTonight(mediaType?: MediaType, genre?: string, friend?: string) {
  // The interface's language, not the device's: the genres named in the reasons
  // sit inside its sentences.
  const language = localeTag(useLocaleStore((state) => state.locale));
  return useQuery({
    queryKey: ['discovery', 'tonight', language, mediaType, genre, friend],
    queryFn: () =>
      apiRequest<TonightResponse>(
        withQuery('/media/tonight', { language, media_type: mediaType, genre, with: friend }),
      ),
    placeholderData: keepPreviousData,
    // Short: right after the services are picked, each minute knows more about
    // what is on them.
    staleTime: 60 * 1000,
  });
}

/** Titles almost everybody knows, without what is in the library already. Never
 *  asked for again while the posters are up: a title must not leave from under
 *  the finger that has just tapped it. */
export function useWellKnown() {
  const language = localeTag(useLocaleStore((state) => state.locale));
  return useQuery({
    queryKey: ['well-known', language],
    queryFn: () =>
      apiRequest<TmdbSearchResult[]>(withQuery('/media/well-known', { language })),
    staleTime: Infinity,
    gcTime: 0,
  });
}

export function useMediaDetail(id: string, type: MediaType) {
  const language = usePreferredLanguage();
  return useQuery({
    queryKey: ['media', id, type, language],
    queryFn: () =>
      apiRequest<Media>(
        withQuery(`/media/${id}`, { type, language }),
      ),
    enabled: Boolean(id),
  });
}

export function useWatchProviders(id: string, type: MediaType) {
  return useQuery({
    queryKey: ['watch-providers', id, type],
    queryFn: () => fetchWatchProviders(id, type),
    enabled: Boolean(id),
    staleTime: 60 * 60 * 1000,
  });
}

export function useCommunityRating(id: string, type: MediaType) {
  return useQuery({
    queryKey: ['community-rating', id, type],
    queryFn: () => fetchCommunityRating(id, type),
    enabled: Boolean(id),
    // Aggregates move slowly; no need to refetch on every visit.
    staleTime: 10 * 60 * 1000,
  });
}

export function useSeasons(id: string, enabled: boolean) {
  return useQuery({
    queryKey: ['seasons', id],
    queryFn: () => apiRequest<Season[]>(`/media/${id}/seasons`),
    enabled: Boolean(id) && enabled,
  });
}

export function useEpisodes(id: string, seasonNumber: number | null) {
  return useQuery({
    queryKey: ['episodes', id, seasonNumber],
    queryFn: () =>
      apiRequest<Episode[]>(`/media/${id}/seasons/${seasonNumber}/episodes`),
    enabled: Boolean(id) && seasonNumber !== null && seasonNumber >= 0,
  });
}

export function useEpisodeDetail(id: string) {
  return useQuery({
    queryKey: ['episode', id],
    queryFn: () => apiRequest<EpisodeDetail>(`/media/episodes/${id}`),
    enabled: Boolean(id),
  });
}

/**
 * Set, change or clear the viewer's reaction. Passing null removes it, which is
 * what tapping the active reaction again does.
 */
export function useSetEpisodeReaction(episodeId: string) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (reaction: EpisodeReaction | null) =>
      reaction === null
        ? apiRequest(`/media/episodes/${episodeId}/reaction`, { method: 'DELETE' })
        : apiRequest(`/media/episodes/${episodeId}/reaction`, {
            method: 'PUT',
            body: { reaction },
          }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['episode', episodeId] });
    },
  });
}
