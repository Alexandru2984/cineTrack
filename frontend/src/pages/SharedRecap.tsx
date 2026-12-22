import { isAxiosError } from 'axios';
import { Clapperboard, Play, Sparkles } from 'lucide-react';
import { useEffect, useState } from 'react';
import { Link, useParams } from 'react-router';

import { LoadingSpinner } from '@/components/LoadingSpinner';
import { RecapDetails } from '@/components/recap/RecapDetails';
import { RecapStory } from '@/components/recap/RecapStory';
import { usePageTitle } from '@/hooks/usePageTitle';
import { useSharedRecap } from '@/hooks/useRecap';
import { useT } from '@/hooks/useT';
import { useAuthStore } from '@/store/auth';

/** Keep a page out of search indexes for as long as it is on screen. */
function useNoIndex() {
  useEffect(() => {
    const meta = document.createElement('meta');
    meta.name = 'robots';
    meta.content = 'noindex';
    document.head.appendChild(meta);
    return () => meta.remove();
  }, []);
}

/** Where a visitor goes from here: to their own recap, or to an account. */
function OwnRecapLink({ className }: { className: string }) {
  const t = useT();
  const authenticated = useAuthStore((state) => state.isAuthenticated)();
  return (
    <Link to={authenticated ? '/wrapped' : '/register'} className={className}>
      {authenticated ? t('recap.ctaMine') : t('recap.ctaRegister')}
    </Link>
  );
}

const CTA =
  'inline-flex min-h-11 items-center justify-center rounded-full px-6 text-sm font-semibold';

/** A recap somebody sent. Whoever opens it came to see the story, so it starts
 *  playing; the page underneath is what is left when they close it. */
export default function SharedRecapPage() {
  const t = useT();
  const { id } = useParams();
  const { data, isPending, error, refetch } = useSharedRecap(id);
  const [playing, setPlaying] = useState(true);
  useNoIndex();

  const heading = data?.username
    ? t('recap.yearOf', { name: data.username })
    : t('recap.yearShared');
  usePageTitle(data ? `${heading}, ${data.recap.year}` : t('recap.yearShared'));

  if (isPending) return <LoadingSpinner />;

  if (!data) {
    const gone = isAxiosError(error) && error.response !== undefined && error.response.status < 500;
    return (
      <div className="mx-auto max-w-3xl px-4 py-16 text-center">
        <Clapperboard
          className="mx-auto h-10 w-10 text-[hsl(var(--muted-foreground))]"
          aria-hidden="true"
        />
        <h1 className="mt-4 text-2xl font-bold">{t('recap.unavailable')}</h1>
        <p className="mt-2 text-[hsl(var(--muted-foreground))]">
          {gone ? t('recap.unavailableHint') : t('wrapped.loadError')}
        </p>
        {gone ? (
          <OwnRecapLink
            className={`${CTA} mt-6 bg-[hsl(var(--primary))] text-[hsl(var(--primary-foreground))]`}
          />
        ) : (
          <button
            type="button"
            onClick={() => void refetch()}
            className={`${CTA} mt-6 border border-[hsl(var(--border))]`}
          >
            {t('common.tryAgain')}
          </button>
        )}
      </div>
    );
  }

  const { recap } = data;
  return (
    <div className="mx-auto max-w-3xl space-y-8 px-4 py-6 sm:py-8">
      <header className="rounded-xl bg-gradient-to-br from-violet-700 to-fuchsia-800 p-6 text-white">
        <p className="flex items-center gap-2 text-sm font-medium">
          <Sparkles className="h-4 w-4 shrink-0" aria-hidden="true" />
          <span className="min-w-0 break-words">{heading}</span>
        </p>
        <h1 className="mt-1 text-3xl font-bold">{recap.year}</h1>
        {recap.total_watches > 0 && (
          <button
            type="button"
            onClick={() => setPlaying(true)}
            className={`${CTA} mt-5 gap-2 bg-white text-violet-950 hover:bg-violet-100`}
          >
            <Play className="h-4 w-4 fill-current" aria-hidden="true" />
            {t('recap.play')}
          </button>
        )}
      </header>

      <RecapDetails data={recap} />

      <section className="rounded-xl border border-[hsl(var(--border))] p-6 text-center">
        <h2 className="text-xl font-bold">{t('recap.ctaTitle')}</h2>
        <p className="mx-auto mt-2 max-w-md text-sm text-[hsl(var(--muted-foreground))]">
          {t('recap.ctaBody')}
        </p>
        <OwnRecapLink
          className={`${CTA} mt-5 bg-[hsl(var(--primary))] text-[hsl(var(--primary-foreground))]`}
        />
      </section>

      {playing && recap.total_watches > 0 && (
        <RecapStory
          recap={recap}
          heading={heading}
          finale={<OwnRecapLink className={`${CTA} bg-white text-violet-950 hover:bg-violet-100`} />}
          onClose={() => setPlaying(false)}
        />
      )}
    </div>
  );
}
