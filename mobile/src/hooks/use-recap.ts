import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';

import { apiRequest } from '@/lib/api';
import { withQuery } from '@/lib/http';
import { shareCard } from '@/lib/share-card';
import { useLocaleStore } from '@/store/locale';
import type { RecapShare } from '@/types';

const shareKey = (year: number) => ['recap', 'share', year] as const;

/** The member's public link for a year, or null while it is off. */
export function useRecapShare(year: number) {
  return useQuery({
    queryKey: shareKey(year),
    queryFn: () =>
      apiRequest<RecapShare | null>(withQuery('/stats/me/wrapped/share', { year })),
  });
}

/** Turn the link on, change what it shows, or turn it off with `null`. */
export function useSetRecapShare(year: number) {
  const queryClient = useQueryClient();
  const locale = useLocaleStore((state) => state.locale);
  return useMutation({
    mutationFn: async (share: { show_username: boolean } | null) => {
      if (!share) {
        await apiRequest<void>(withQuery('/stats/me/wrapped/share', { year }), {
          method: 'DELETE',
        });
        return null;
      }
      return apiRequest<RecapShare>('/stats/me/wrapped/share', {
        method: 'PUT',
        body: {
          ...share,
          year,
          locale,
          utc_offset_minutes: -new Date().getTimezoneOffset(),
        },
      });
    },
    onSuccess: (share) => queryClient.setQueryData(shareKey(year), share),
  });
}

export function useShareRecapCard(year: number) {
  const locale = useLocaleStore((state) => state.locale);
  return useMutation({
    mutationFn: () =>
      shareCard(
        '/stats/me/wrapped/card.png',
        { year, lang: locale, utc_offset_minutes: -new Date().getTimezoneOffset() },
        String(year),
      ),
  });
}
