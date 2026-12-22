import { keepPreviousData, useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import api from '@/lib/api';
import { useLocaleStore } from '@/store/locale';
import type {
  CommunityRating,
  DiscoveryResponse,
  Episode,
  EpisodeDetail,
  EpisodeReaction,
  Media,
  Season,
  TmdbSearchResponse,
  TmdbSearchResult,
  TonightResponse,
  WatchProviders,
} from '@/types';

export function preferredLanguage() {
  const language = typeof navigator === 'undefined' ? '' : navigator.language;
  return /^[A-Za-z]{2}(?:-[A-Za-z]{2})?$/.test(language) ? language : 'en-US';
}

export function useSearch(query: string, type?: string, page = 1) {
  const language = preferredLanguage();
  return useQuery<TmdbSearchResponse>({
    queryKey: ['search', query, type, page, language],
    queryFn: async () => {
      const params: Record<string, string> = { q: query, page: String(page), language };
      if (type) params.type = type;
      const res = await api.get('/media/search', { params });
      return res.data;
    },
    enabled: query.length >= 2,
  });
}

/** Tell the recommender a suggestion was wrong.
 *
 *  Invalidates discovery so the row refills without the dismissed title. The
 *  backend is idempotent, so a double tap while the list is refreshing is not
 *  an error. */
export function useDismissRecommendation() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (item: { tmdb_id: number; media_type: string; restore?: boolean }) => {
      const type = item.media_type === 'tv' ? 'tv' : 'movie';
      const url = `/media/discovery/dismiss/${type}/${item.tmdb_id}`;
      await (item.restore ? api.delete(url) : api.post(url));
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['discovery'] });
    },
  });
}

export function useDiscovery() {
  const language = preferredLanguage();
  return useQuery<DiscoveryResponse>({
    queryKey: ['discovery', language],
    queryFn: async () => {
      const res = await api.get('/media/discovery', { params: { language } });
      return res.data;
    },
    staleTime: 10 * 60 * 1000,
  });
}

/** Under `discovery`, because everything that changes a member's library or
 *  history already invalidates that key, and this answers from both. */
export function useTonight(mediaType?: 'movie' | 'tv', genre?: string, friend?: string) {
  // The interface's language, not the browser's: the genres named in the reasons
  // sit inside its sentences.
  const language = useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
  return useQuery<TonightResponse>({
    queryKey: ['discovery', 'tonight', language, mediaType, genre, friend],
    queryFn: async () => {
      const params = { language, media_type: mediaType, genre, with: friend };
      const res = await api.get('/media/tonight', { params });
      return res.data;
    },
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
  const language = useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
  return useQuery<TmdbSearchResult[]>({
    queryKey: ['well-known', language],
    queryFn: async () => {
      const res = await api.get('/media/well-known', { params: { language } });
      return res.data;
    },
    staleTime: Infinity,
    gcTime: 0,
  });
}

export function useMediaDetail(id: string, type: string) {
  const language = preferredLanguage();
  return useQuery<Media>({
    queryKey: ['media', id, type, language],
    queryFn: async () => {
      const res = await api.get(`/media/${id}`, { params: { type, language } });
      return res.data;
    },
    enabled: !!id,
  });
}

export function useWatchProviders(id: string, type: string, region?: string) {
  return useQuery<WatchProviders>({
    queryKey: ['watch-providers', id, type, region ?? 'default'],
    queryFn: async () => {
      const params: Record<string, string> = { type };
      if (region) params.region = region;
      const res = await api.get(`/media/${id}/watch-providers`, { params });
      return res.data;
    },
    enabled: !!id,
    staleTime: 60 * 60 * 1000,
  });
}

export function useCommunityRating(id: string, type: string) {
  return useQuery<CommunityRating>({
    queryKey: ['community-rating', id, type],
    queryFn: async () => {
      const res = await api.get(`/media/${id}/community-rating`, { params: { type } });
      return res.data;
    },
    enabled: !!id,
    // Aggregates move slowly; a member rating a title does not need to reflect
    // on every other viewer's page immediately.
    staleTime: 10 * 60 * 1000,
  });
}

export function useSeasons(id: string) {
  return useQuery<Season[]>({
    queryKey: ['seasons', id],
    queryFn: async () => {
      const res = await api.get(`/media/${id}/seasons`);
      return res.data;
    },
    enabled: !!id,
  });
}

export function useEpisodes(id: string, seasonNumber: number | null) {
  return useQuery<Episode[]>({
    queryKey: ['episodes', id, seasonNumber],
    queryFn: async () => {
      const res = await api.get(`/media/${id}/seasons/${seasonNumber}/episodes`);
      return res.data;
    },
    enabled: !!id && seasonNumber !== null && seasonNumber >= 0,
  });
}

export function useEpisodeDetail(id: string | undefined) {
  return useQuery<EpisodeDetail>({
    queryKey: ['episode', id],
    queryFn: async () => {
      const response = await api.get<EpisodeDetail>(`/media/episodes/${id}`);
      return response.data;
    },
    enabled: Boolean(id),
  });
}

/**
 * Set, change or clear the viewer's reaction to an episode. Passing null
 * removes it, which is what tapping the active reaction again does.
 */
export function useSetEpisodeReaction(episodeId: string | undefined) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: async (reaction: EpisodeReaction | null) => {
      if (reaction === null) {
        await api.delete(`/media/episodes/${episodeId}/reaction`);
        return;
      }
      await api.put(`/media/episodes/${episodeId}/reaction`, { reaction });
    },
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ['episode', episodeId] });
    },
  });
}
