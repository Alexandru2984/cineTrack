import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { utcOffsetMinutes } from '@/hooks/useStats';
import api from '@/lib/api';
import { useLocaleStore } from '@/store/locale';
import type { RecapShare, SharedRecap } from '@/types';

const shareKey = (year: number) => ['recap', 'share', year] as const;

/** The member's public link for a year, or null while it is off. */
export function useRecapShare(year: number) {
  return useQuery<RecapShare | null>({
    queryKey: shareKey(year),
    queryFn: async () => {
      const response = await api.get<RecapShare | null>('/stats/me/wrapped/share', {
        params: { year: String(year) },
      });
      return response.data;
    },
  });
}

/** Turn the link on, change what it shows, or turn it off with `null`. */
export function useSetRecapShare(year: number) {
  const queryClient = useQueryClient();
  const locale = useLocaleStore((state) => state.locale);
  return useMutation({
    mutationFn: async (share: { show_username: boolean } | null) => {
      if (!share) {
        await api.delete('/stats/me/wrapped/share', { params: { year: String(year) } });
        return null;
      }
      const response = await api.put<RecapShare>('/stats/me/wrapped/share', {
        ...share,
        year,
        locale,
        utc_offset_minutes: utcOffsetMinutes(),
      });
      return response.data;
    },
    onSuccess: (share) => queryClient.setQueryData(shareKey(year), share),
  });
}

/** Fetch the picture for a year. Kept for a minute, so a second tap shares it
 *  without another wait. */
export function useRecapCard(year: number) {
  const queryClient = useQueryClient();
  const locale = useLocaleStore((state) => state.locale);
  return () =>
    queryClient.fetchQuery<Blob>({
      queryKey: ['recap', 'card', year, locale],
      queryFn: async () => {
        const response = await api.get<Blob>('/stats/me/wrapped/card.png', {
          params: {
            year: String(year),
            lang: locale,
            utc_offset_minutes: String(utcOffsetMinutes()),
          },
          responseType: 'blob',
        });
        return response.data;
      },
      staleTime: 60_000,
    });
}

export function useSharedRecap(id: string | undefined) {
  return useQuery<SharedRecap>({
    queryKey: ['recap', 'shared', id],
    queryFn: async () => {
      const response = await api.get<SharedRecap>(`/recaps/${encodeURIComponent(id ?? '')}`);
      return response.data;
    },
    enabled: Boolean(id),
    retry: false,
  });
}
