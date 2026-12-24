import { Megaphone, X } from 'lucide-react';
import { Link } from 'react-router';

import { useT } from '@/hooks/useT';
import { useNewsStore } from '@/store/news';

/** Says once, on the home page, that there is something new. */
export function NewsCard() {
  const t = useT();
  const hideCard = useNewsStore((state) => state.hideCard);

  return (
    <section
      aria-labelledby="news-card-heading"
      className="relative flex flex-col gap-3 rounded-xl border border-[hsl(var(--border))] bg-[hsl(var(--card))] p-4 pr-14 sm:flex-row sm:items-center sm:gap-4 sm:p-5 sm:pr-16"
    >
      <Megaphone
        className="hidden h-7 w-7 shrink-0 text-[hsl(var(--primary))] sm:block"
        aria-hidden="true"
      />
      <div className="min-w-0 flex-1">
        <h2 id="news-card-heading" className="font-semibold">
          {t('news.cardTitle')}
        </h2>
        <p className="mt-0.5 text-sm text-[hsl(var(--muted-foreground))]">{t('news.cardBody')}</p>
      </div>
      <Link
        to="/whats-new"
        className="inline-flex min-h-10 shrink-0 items-center self-start rounded-full bg-[hsl(var(--primary))] px-5 text-sm font-semibold text-[hsl(var(--primary-foreground))] hover:opacity-90 sm:self-auto"
      >
        {t('news.cardOpen')}
      </Link>
      <button
        type="button"
        onClick={hideCard}
        aria-label={t('news.cardHide')}
        className="absolute right-2 top-2 flex h-10 w-10 items-center justify-center rounded-full text-[hsl(var(--muted-foreground))] hover:bg-[hsl(var(--accent))] hover:text-[hsl(var(--foreground))]"
      >
        <X className="h-5 w-5" aria-hidden="true" />
      </button>
    </section>
  );
}
