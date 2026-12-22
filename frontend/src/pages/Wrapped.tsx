import { useState } from 'react';
import { Link } from 'react-router';
import { Clapperboard, Play, Sparkles } from 'lucide-react';
import { LoadingSpinner } from '@/components/LoadingSpinner';
import { RecapDetails } from '@/components/recap/RecapDetails';
import { RecapSharePanel } from '@/components/recap/RecapSharePanel';
import { RecapStory } from '@/components/recap/RecapStory';
import { RecapImageButton } from '@/components/recap/RecapImageButton';
import { usePageTitle } from '@/hooks/usePageTitle';
import { useWrapped } from '@/hooks/useStats';
import { useT } from '@/hooks/useT';
import { recapYear } from '@/lib/recap';

export default function WrappedPage() {
  const t = useT();
  const currentYear = new Date().getFullYear();
  const [year, setYear] = useState(() => recapYear());
  const [playing, setPlaying] = useState(false);
  usePageTitle(`${year} Wrapped`);
  const { data, isLoading, isError } = useWrapped(year);
  const hasRecap = data !== undefined && data.total_watches > 0;
  const years = Array.from({ length: 5 }, (_, index) => currentYear - index);

  return (
    <div className="mx-auto max-w-3xl px-4 py-6 sm:py-8">
      <div className="mb-6 rounded-xl bg-gradient-to-br from-[hsl(var(--primary))] to-purple-600 p-6 text-white">
        <div className="flex flex-wrap items-center justify-between gap-3">
          <div>
            <p className="flex items-center gap-2 text-sm font-medium opacity-90">
              <Sparkles className="h-4 w-4" aria-hidden="true" /> {t('stats.yourWrapped')}
            </p>
            <h1 className="mt-1 text-3xl font-bold">{year}</h1>
          </div>
          <label className="flex items-center gap-2 text-sm">
            <span className="opacity-90">{t('wrapped.year')}</span>
            <select
              value={year}
              onChange={(e) => setYear(Number(e.target.value))}
              className="rounded-md border border-white/40 bg-white/10 px-2 py-1 text-sm text-white focus:outline-none"
            >
              {years.map((option) => (
                <option key={option} value={option} className="text-black">
                  {option}
                </option>
              ))}
            </select>
          </label>
        </div>
        {hasRecap && (
          <button
            type="button"
            onClick={() => setPlaying(true)}
            className="mt-5 inline-flex min-h-11 items-center gap-2 rounded-full bg-white px-6 text-sm font-semibold text-violet-950 hover:bg-violet-100"
          >
            <Play className="h-4 w-4 fill-current" aria-hidden="true" />
            {t('recap.play')}
          </button>
        )}
      </div>

      {isLoading ? (
        <LoadingSpinner />
      ) : isError ? (
        <p className="py-12 text-center text-sm text-[hsl(var(--destructive))]">
          {t('wrapped.loadError')}
        </p>
      ) : !data || data.total_watches === 0 ? (
        <div className="py-12 text-center text-[hsl(var(--muted-foreground))]">
          <Clapperboard className="mx-auto h-10 w-10" aria-hidden="true" />
          <p className="mt-3">
            {data && data.backfilled_watches > 0
              ? t('recap.onlyBackfilled', { year })
              : t('wrapped.noHistory', { year })}
          </p>
          <Link to="/stats" className="mt-2 inline-block text-sm text-[hsl(var(--primary))] hover:underline">
            {t('wrapped.backToStats')}
          </Link>
        </div>
      ) : (
        <div className="space-y-8">
          <RecapSharePanel key={year} year={year} />
          <RecapDetails data={data} />
          {data.backfilled_watches > 0 && (
            <p className="text-sm text-[hsl(var(--muted-foreground))]">
              {t('recap.backfilled', { count: data.backfilled_watches })}
            </p>
          )}
        </div>
      )}
      {playing && data && hasRecap && (
        <RecapStory
          recap={data}
          heading={t('recap.yearMine')}
          finale={<RecapImageButton year={year} />}
          onClose={() => setPlaying(false)}
        />
      )}
    </div>
  );
}
