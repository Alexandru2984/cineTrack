import { Sparkles, X } from 'lucide-react';
import { useState } from 'react';
import { Link } from 'react-router';

import { useT } from '@/hooks/useT';
import { isRecapSeason, recapYear } from '@/lib/recap';

const dismissedKey = (year: number) => `vazute-recap-banner-${year}`;

function wasDismissed(year: number): boolean {
  try {
    return localStorage.getItem(dismissedKey(year)) !== null;
  } catch {
    return false;
  }
}

/** Says the year's recap is there, while the year is ending. It lived behind a
 *  button on the statistics page, and in a month two people found it. */
export function RecapBanner() {
  const t = useT();
  const year = recapYear();
  const [hidden, setHidden] = useState(() => !isRecapSeason() || wasDismissed(year));
  if (hidden) return null;

  const dismiss = () => {
    setHidden(true);
    try {
      localStorage.setItem(dismissedKey(year), '1');
    } catch {
      // Without storage it stays hidden until the next visit.
    }
  };

  return (
    <section
      aria-labelledby="recap-banner-heading"
      className="flex items-center gap-4 rounded-xl bg-gradient-to-br from-violet-700 to-fuchsia-800 p-4 text-white sm:p-5"
    >
      <Sparkles className="hidden h-8 w-8 shrink-0 sm:block" aria-hidden="true" />
      <div className="min-w-0 flex-1">
        <h2 id="recap-banner-heading" className="font-semibold sm:text-lg">
          {t('recap.bannerTitle', { year })}
        </h2>
        <p className="mt-0.5 text-sm text-white/90">{t('recap.bannerBody')}</p>
      </div>
      <Link
        to="/wrapped"
        className="inline-flex min-h-10 shrink-0 items-center rounded-full bg-white px-5 text-sm font-semibold text-violet-950 hover:bg-violet-100"
      >
        {t('recap.bannerOpen')}
      </Link>
      <button
        type="button"
        onClick={dismiss}
        aria-label={t('recap.bannerDismiss')}
        className="flex h-10 w-10 shrink-0 items-center justify-center rounded-full hover:bg-white/15"
      >
        <X className="h-5 w-5" aria-hidden="true" />
      </button>
    </section>
  );
}
