import { Star } from 'lucide-react';
import { useEffect } from 'react';

import { useUpdateTracking } from '@/hooks/useTracking';
import { useT } from '@/hooks/useT';
import { getApiErrorMessage } from '@/lib/api';

/** Ten stars for a title that has been seen. One tap rates it, and nothing
 *  happens to somebody who does not. */
export function TitleRating({
  trackingId,
  rating,
}: {
  trackingId: string;
  rating: number | null;
}) {
  const t = useT();
  const update = useUpdateTracking();
  const { reset } = update;
  // What was just chosen, until the server's answer has been read back. From
  // then on the entry speaks for itself: it can be rated elsewhere too.
  useEffect(() => reset(), [rating, reset]);
  const shown =
    update.variables && !update.isError ? (update.variables.rating ?? null) : rating;
  const rate = (value: number | null) => update.mutate({ id: trackingId, rating: value });

  return (
    <div>
      <div className="flex min-h-8 items-center gap-3 text-sm text-[hsl(var(--muted-foreground))]">
        <span>
          {shown === null ? t('titleRating.label') : t('titleRating.yours', { rating: shown })}
        </span>
        {shown !== null && (
          <button
            type="button"
            onClick={() => rate(null)}
            disabled={update.isPending}
            className="min-h-8 underline-offset-2 hover:underline disabled:opacity-60"
          >
            {t('feedback.clearRating')}
          </button>
        )}
      </div>
      <div role="group" aria-label={t('feedback.rating')} className="-ml-1 flex max-w-sm">
        {Array.from({ length: 10 }, (_, index) => index + 1).map((value) => (
          <button
            key={value}
            type="button"
            aria-label={t('titleRating.give', { rating: value })}
            aria-pressed={shown === value}
            disabled={update.isPending}
            onClick={() => rate(value)}
            className="flex h-11 min-w-0 flex-1 items-center justify-center transition-transform hover:scale-110"
          >
            <Star
              className={`h-6 w-6 ${
                shown !== null && value <= shown
                  ? 'fill-amber-500 text-amber-500'
                  : 'text-[hsl(var(--muted-foreground))]'
              }`}
              aria-hidden="true"
            />
          </button>
        ))}
      </div>
      {update.isError && (
        <p role="alert" className="text-sm text-[hsl(var(--destructive))]">
          {getApiErrorMessage(update.error, t('titleRating.error'))}
        </p>
      )}
    </div>
  );
}
