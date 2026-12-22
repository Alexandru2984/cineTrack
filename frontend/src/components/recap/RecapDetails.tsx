import { CalendarRange, Clapperboard, Clock, Film, Flame, Sparkles, Tv } from 'lucide-react';
import { Link } from 'react-router';

import { useT } from '@/hooks/useT';
import { formatDay } from '@/lib/recap';
import { getPosterUrl } from '@/lib/utils';
import { useLocaleStore } from '@/store/locale';
import type { WrappedStats } from '@/types';

/** Locale-aware single-letter month initials (Intl "narrow" month). */
function monthInitials(tag: string): string[] {
  const format = new Intl.DateTimeFormat(tag, { month: 'narrow' });
  return Array.from({ length: 12 }, (_, index) => format.format(new Date(2020, index, 1)));
}

function StatTile({
  icon: Icon,
  label,
  value,
}: {
  icon: typeof Film;
  label: string;
  value: string | number;
}) {
  return (
    <div className="rounded-lg border border-[hsl(var(--border))] p-4">
      <Icon className="h-5 w-5 text-[hsl(var(--primary))]" aria-hidden="true" />
      <div className="mt-2 text-2xl font-bold">{value}</div>
      <div className="text-xs text-[hsl(var(--muted-foreground))]">{label}</div>
    </div>
  );
}

/** The recap as a page: every figure at once, for reading rather than showing. */
export function RecapDetails({ data }: { data: WrappedStats }) {
  const t = useT();
  const locale = useLocaleStore((state) => state.locale);
  const tag = locale === 'ro' ? 'ro-RO' : 'en-US';
  const monthLabels = monthInitials(tag);
  const maxMonth = Math.max(1, ...data.monthly.map((m) => m.count));
  const maxGenre = Math.max(1, ...data.top_genres.map((g) => g.count));

  return (
    <div className="space-y-8">
      <div className="grid grid-cols-2 gap-3 sm:grid-cols-3">
        <StatTile icon={Sparkles} label={t('wrapped.titlesWatched')} value={data.distinct_titles} />
        <StatTile icon={Clock} label={t('wrapped.hours')} value={Math.round(data.total_hours)} />
        <StatTile icon={Clapperboard} label={t('wrapped.totalPlays')} value={data.total_watches} />
        <StatTile icon={Film} label={t('wrapped.movies')} value={data.movies_watched} />
        <StatTile icon={Tv} label={t('wrapped.episodes')} value={data.episodes_watched} />
        <StatTile icon={Flame} label={t('wrapped.longestStreak')} value={`${data.longest_streak}d`} />
      </div>

      {data.first_watch && data.last_watch && (
        <p className="flex items-center gap-2 text-sm text-[hsl(var(--muted-foreground))]">
          <CalendarRange className="h-4 w-4" aria-hidden="true" />
          {t('wrapped.dateRange', {
            from: formatDay(data.first_watch, tag),
            to: formatDay(data.last_watch, tag),
          })}
        </p>
      )}

      {data.top_shows.length > 0 && (
        <section>
          <h2 className="mb-3 text-lg font-semibold">{t('wrapped.mostWatched')}</h2>
          <div className="flex gap-3 overflow-x-auto pb-2">
            {data.top_shows.map((title) => (
              <Link
                key={`${title.media_type}-${title.tmdb_id}`}
                to={`/media/${title.tmdb_id}?type=${title.media_type}`}
                className="w-28 shrink-0"
              >
                <div className="aspect-[2/3] overflow-hidden rounded-lg bg-[hsl(var(--muted))]">
                  {title.poster_path ? (
                    <img
                      src={getPosterUrl(title.poster_path, 'w185')}
                      alt={title.title}
                      loading="lazy"
                      decoding="async"
                      className="h-full w-full object-cover"
                    />
                  ) : (
                    <div className="flex h-full items-center justify-center">
                      <Film className="h-8 w-8 text-[hsl(var(--muted-foreground))]" aria-hidden="true" />
                    </div>
                  )}
                </div>
                <p className="mt-1 line-clamp-1 text-sm font-medium">{title.title}</p>
                <p className="text-xs text-[hsl(var(--muted-foreground))]">
                  {title.count === 1
                    ? t('wrapped.playsOne')
                    : t('wrapped.playsMany', { count: title.count })}
                </p>
              </Link>
            ))}
          </div>
        </section>
      )}

      {data.top_genres.length > 0 && (
        <section>
          <h2 className="mb-3 text-lg font-semibold">{t('wrapped.topGenres')}</h2>
          <ul className="space-y-2">
            {data.top_genres.map((genre) => (
              <li key={genre.genre} className="flex items-center gap-3">
                <span className="w-24 shrink-0 text-sm">{genre.genre}</span>
                <div className="h-2.5 flex-1 overflow-hidden rounded-full bg-[hsl(var(--muted))]">
                  <div
                    className="h-full rounded-full bg-[hsl(var(--primary))]"
                    style={{ width: `${(genre.count / maxGenre) * 100}%` }}
                  />
                </div>
                <span className="w-8 shrink-0 text-right text-sm text-[hsl(var(--muted-foreground))]">
                  {genre.count}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}

      <section>
        <h2 className="mb-3 text-lg font-semibold">{t('wrapped.byMonth')}</h2>
        <div className="flex h-28 items-end gap-1.5">
          {data.monthly.map((month, index) => (
            <div key={month.month} className="flex h-full flex-1 flex-col items-center">
              <div className="flex w-full flex-1 items-end">
                <div
                  className="w-full rounded-t bg-[hsl(var(--primary))]"
                  style={{ height: `${maxMonth ? (month.count / maxMonth) * 100 : 0}%` }}
                  title={t('wrapped.monthTooltip', { count: month.count, month: month.month })}
                />
              </div>
              <span className="mt-1 text-[10px] text-[hsl(var(--muted-foreground))]">
                {monthLabels[index]}
              </span>
            </div>
          ))}
        </div>
      </section>
    </div>
  );
}
