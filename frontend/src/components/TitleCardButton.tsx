import { useQueryClient } from '@tanstack/react-query';

import { ShareImageButton } from '@/components/ShareImageButton';
import { preferredLanguage } from '@/hooks/useMedia';
import api from '@/lib/api';
import { useLocaleStore } from '@/store/locale';

/** Sends a picture of one title or episode. `says` is whatever the member has
 *  put on it, a status or a rating: when that changes, the picture is redrawn. */
export function TitleCardButton({
  path,
  type,
  says,
  name,
}: {
  path: string;
  type?: 'movie' | 'tv';
  says: string;
  name: string;
}) {
  const queryClient = useQueryClient();
  const lang = useLocaleStore((state) => state.locale);
  const language = preferredLanguage();

  const fetchCard = () =>
    queryClient.fetchQuery<Blob>({
      queryKey: ['title-card', path, type, says, lang, language],
      queryFn: async () => {
        const response = await api.get<Blob>(`/media/${path}/card.png`, {
          params: { ...(type ? { type } : {}), lang, language },
          responseType: 'blob',
        });
        return response.data;
      },
      staleTime: 60_000,
    });

  return (
    <ShareImageButton
      fetchCard={fetchCard}
      name={`vazute-${name}.png`}
      buttonClassName="rounded-md border border-[hsl(var(--border))] px-4 hover:bg-[hsl(var(--secondary))]"
    />
  );
}
