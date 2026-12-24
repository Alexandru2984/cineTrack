import {
  ChevronRight,
  Image,
  Import,
  ListChecks,
  Megaphone,
  MonitorPlay,
  Popcorn,
  Sparkles,
  Users,
  Wrench,
  type LucideIcon,
} from 'lucide-react';
import { useEffect } from 'react';
import { Link } from 'react-router';

import { usePageMeta } from '@/hooks/usePageMeta';
import { useT } from '@/hooks/useT';
import type { Locale } from '@/lib/i18n';
import { NEWS } from '@/lib/news';
import { useLocaleStore } from '@/store/locale';
import { useNewsStore } from '@/store/news';

const ICONS: Record<string, LucideIcon> = {
  recap: Sparkles,
  tonight: Popcorn,
  services: MonitorPlay,
  together: Users,
  import: Import,
  tidy: ListChecks,
  picture: Image,
};

/** The date is a day, not a moment: read in UTC it is the same day everywhere. */
function day(date: string, locale: Locale): string {
  return new Date(date).toLocaleDateString(locale === 'ro' ? 'ro-RO' : 'en-GB', {
    day: 'numeric',
    month: 'long',
    year: 'numeric',
    timeZone: 'UTC',
  });
}

export default function WhatsNewPage() {
  const t = useT();
  const locale = useLocaleStore((state) => state.locale);
  const open = useNewsStore((state) => state.open);
  usePageMeta({ title: t('news.title'), path: '/whats-new' });

  useEffect(() => open(), [open]);

  return (
    <div className="mx-auto w-full max-w-3xl px-4 py-8 sm:px-6 sm:py-12">
      <header className="border-b border-[hsl(var(--border))] pb-6">
        <h1 className="flex items-center gap-2 text-2xl font-bold sm:text-3xl">
          <Megaphone className="h-7 w-7 text-[hsl(var(--primary))]" aria-hidden="true" />
          {t('news.title')}
        </h1>
        <p className="mt-2 text-sm text-[hsl(var(--muted-foreground))]">{t('news.intro')}</p>
      </header>

      <div className="divide-y divide-[hsl(var(--border))]">
        {NEWS.map((release) => (
          <section key={release.date} aria-labelledby={`news-${release.date}`} className="py-8">
            <h2 id={`news-${release.date}`} className="text-lg font-semibold">
              <time dateTime={release.date}>{day(release.date, locale)}</time>
            </h2>

            {release.features && (
              <ul className="mt-5 space-y-7">
                {release.features.map((feature) => {
                  const Icon = ICONS[feature.key] ?? Sparkles;
                  const title = feature.title[locale];
                  return (
                    <li key={feature.key} className="flex gap-4">
                      <span className="flex h-10 w-10 shrink-0 items-center justify-center rounded-lg bg-[hsl(var(--accent))] text-[hsl(var(--primary))]">
                        <Icon className="h-5 w-5" aria-hidden="true" />
                      </span>
                      <div className="min-w-0">
                        <h3 className="font-semibold">{title}</h3>
                        <p className="mt-1 text-sm leading-6 text-[hsl(var(--muted-foreground))]">
                          {feature.body[locale]}
                        </p>
                        <Link
                          to={feature.to}
                          aria-label={t('news.tryAria', { feature: title })}
                          className="mt-1 inline-flex min-h-10 items-center gap-1 text-sm font-medium text-[hsl(var(--primary))] hover:underline"
                        >
                          {t('news.try')}
                          <ChevronRight className="h-4 w-4" aria-hidden="true" />
                        </Link>
                      </div>
                    </li>
                  );
                })}
              </ul>
            )}

            {release.fixes && (
              <div className={release.features ? 'mt-8' : 'mt-5'}>
                <h3 className="flex items-center gap-2 text-sm font-semibold">
                  <Wrench
                    className="h-4 w-4 text-[hsl(var(--muted-foreground))]"
                    aria-hidden="true"
                  />
                  {t('news.fixes')}
                </h3>
                <ul className="mt-3 list-disc space-y-2 pl-5 text-sm leading-6 text-[hsl(var(--muted-foreground))]">
                  {release.fixes.map((fix) => (
                    <li key={fix.en}>{fix[locale]}</li>
                  ))}
                </ul>
              </div>
            )}
          </section>
        ))}
      </div>
    </div>
  );
}
