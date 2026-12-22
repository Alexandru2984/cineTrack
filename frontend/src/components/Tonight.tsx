import { ChevronDown, Loader2, Popcorn, RefreshCw, X } from 'lucide-react';
import { useEffect, useId, useRef, useState } from 'react';
import { Link } from 'react-router';

import { useDismissRecommendation, useTonight, useWatchProviders } from '@/hooks/useMedia';
import { useT } from '@/hooks/useT';
import { getApiErrorMessage } from '@/lib/api';
import { ago, countryName, formatRuntime, getLogoUrl, getPosterUrl } from '@/lib/utils';
import { useLocaleStore } from '@/store/locale';
import type { TonightPick, WatchProviderEntry } from '@/types';

const ROUND = 3;
const MAX_LOGOS = 3;

const chip =
  'min-h-10 rounded-full border px-4 text-sm font-medium transition-colors aria-pressed:border-[hsl(var(--primary))] aria-pressed:bg-[hsl(var(--primary))] aria-pressed:text-[hsl(var(--primary-foreground))] border-[hsl(var(--border))] hover:bg-[hsl(var(--secondary))]';

function useLocaleTag() {
  return useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
}

const providerRow =
  'flex min-h-8 flex-wrap items-center gap-1.5 text-xs text-[hsl(var(--muted-foreground))]';

function Logos({ providers }: { providers: WatchProviderEntry[] }) {
  return (
    <>
      {providers.slice(0, MAX_LOGOS).map((provider) =>
        provider.logo_path ? (
          <img
            key={provider.provider_id}
            src={getLogoUrl(provider.logo_path)}
            alt={provider.name}
            title={provider.name}
            className="h-7 w-7 rounded-md border border-[hsl(var(--border))]"
          />
        ) : (
          <span key={provider.provider_id}>{provider.name}</span>
        ),
      )}
      {providers.length > MAX_LOGOS && <span>+{providers.length - MAX_LOGOS}</span>}
    </>
  );
}

/** Where to watch it, small: the title's own page has the whole list. */
function Providers({ pick }: { pick: TonightPick }) {
  const t = useT();
  const tag = useLocaleTag();
  const { data } = useWatchProviders(String(pick.tmdb_id), pick.media_type);
  const stream = data?.stream ?? [];
  const paid = [...(data?.rent ?? []), ...(data?.buy ?? [])].filter(
    (entry, index, all) =>
      all.findIndex((other) => other.provider_id === entry.provider_id) === index,
  );
  const providers = stream.length > 0 ? stream : paid;

  // The height is held from the start, so an answer never moves the buttons.
  return (
    <div className={providerRow}>
      {!data ? null : providers.length === 0 ? (
        t('tonight.nowhere', { region: countryName(data.region, tag) })
      ) : (
        <>
          <span>{t(stream.length > 0 ? 'tonight.streamOn' : 'tonight.payOn')}</span>
          <Logos providers={providers} />
        </>
      )}
    </div>
  );
}

function Pick({
  pick,
  friend,
  onDismiss,
}: {
  pick: TonightPick;
  friend?: string;
  onDismiss: () => void;
}) {
  const t = useT();
  const tag = useLocaleTag();
  const { reason, next_episode: next } = pick;
  const href = `/media/${pick.tmdb_id}?type=${pick.media_type}`;

  const about = [
    next
      ? `S${String(next.season_number).padStart(2, '0')}E${String(next.episode_number).padStart(2, '0')}`
      : t(pick.media_type === 'tv' ? 'tonight.newSeries' : 'tonight.film'),
    pick.runtime_minutes ? formatRuntime(pick.runtime_minutes) : null,
    pick.release_date?.slice(0, 4),
  ];
  const why = () => {
    switch (reason.kind) {
      case 'next_episode':
        return t('tonight.whyNext', { when: next ? ago(next.last_watched_at, tag) : '' });
      case 'taste':
        return t('tonight.whyTaste', { genres: reason.genres.join(', ') });
      case 'well_rated':
        return t('tonight.whyRated', { rating: pick.vote_average?.toFixed(1) ?? '' });
      case 'on_list':
        return t('tonight.whyListed', {
          when: new Intl.DateTimeFormat(tag, { month: 'long', year: 'numeric' }).format(
            new Date(pick.added_at),
          ),
        });
      case 'on_both':
        return t(next ? 'tonight.whySamePlace' : 'tonight.whyBoth');
      case 'new_to_friend':
        return t('tonight.whyNewToFriend', { name: friend ?? '' });
    }
  };

  return (
    <li className="flex gap-3 rounded-lg border border-[hsl(var(--border))] p-3">
      <Link to={href} className="shrink-0" tabIndex={-1} aria-hidden="true">
        <img
          src={getPosterUrl(pick.poster_path, 'w185')}
          alt=""
          className="h-36 w-24 rounded-md bg-[hsl(var(--secondary))] object-cover"
        />
      </Link>
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <Link to={href} className="line-clamp-2 font-semibold hover:underline">
          {pick.title}
        </Link>
        <p className="text-xs text-[hsl(var(--muted-foreground))]">
          {about.filter(Boolean).join(' · ')}
        </p>
        <p className="line-clamp-2 text-sm">{why()}</p>
        {pick.services.length > 0 ? (
          <div className={providerRow}>
            <span className="font-medium text-[hsl(var(--foreground))]">{t('tonight.haveOn')}</span>
            <Logos providers={pick.services} />
          </div>
        ) : (
          <Providers pick={pick} />
        )}
        <button
          type="button"
          onClick={onDismiss}
          aria-label={t('dashboard.notInterestedFor', { title: pick.title })}
          className="-mb-1.5 -ml-2 mt-auto inline-flex min-h-9 items-center gap-1 self-start rounded-md px-2 text-xs text-[hsl(var(--muted-foreground))] hover:bg-[hsl(var(--secondary))]"
        >
          <X className="h-3.5 w-3.5" aria-hidden="true" />
          {t('dashboard.notInterested')}
        </button>
      </div>
    </li>
  );
}

function Picks({ startWith }: { startWith?: string }) {
  const t = useT();
  const [mediaType, setMediaType] = useState<'movie' | 'tv'>();
  const [genre, setGenre] = useState<string>();
  const [friend, setFriend] = useState(startWith);
  const [round, setRound] = useState(0);
  const [dismissed, setDismissed] = useState<TonightPick[]>([]);
  const list = useRef<HTMLUListElement>(null);
  const tonight = useTonight(mediaType, genre, friend);
  const dismissal = useDismissRecommendation();

  const hidden = new Set(dismissed.map((pick) => pick.media_id));
  const picks = (tonight.data?.picks ?? []).filter((pick) => !hidden.has(pick.media_id));
  // The last title of the last round can be dismissed from under it.
  const start = round * ROUND < picks.length ? round * ROUND : 0;
  const last = dismissed.at(-1);
  const filtered = mediaType !== undefined || genre !== undefined;

  const friends = tonight.data?.friends ?? [];
  // First, where a phone shows them, and still there when the answer is that the
  // two no longer follow each other.
  const company = startWith
    ? [startWith, ...friends.filter((name) => name !== startWith)]
    : friends;

  const narrow = (type: typeof mediaType, to: typeof genre) => {
    setMediaType(type);
    setGenre(to);
    setRound(0);
  };
  const watchWith = (name?: string) => {
    setFriend(name);
    narrow(undefined, undefined);
  };
  const showOthers = () => {
    setRound(start / ROUND + 1);
    // On a phone the button is a screen below the first of the three.
    if ((list.current?.getBoundingClientRect().top ?? 0) < 0) {
      list.current?.scrollIntoView({ block: 'start', behavior: 'smooth' });
    }
  };
  const dismiss = (pick: TonightPick, restore = false) => {
    const without = (list: TonightPick[]) =>
      list.filter((other) => other.media_id !== pick.media_id);
    setDismissed((list) => (restore ? without(list) : [...without(list), pick]));
    dismissal.mutate(
      { tmdb_id: pick.tmdb_id, media_type: pick.media_type, restore },
      { onError: () => setDismissed((list) => (restore ? [...list, pick] : without(list))) },
    );
  };

  return (
    <div className="space-y-4 pt-4">
      <div className="space-y-2">
        {company.length > 0 && (
          <div
            role="group"
            aria-label={t('tonight.withAria')}
            className="-mx-4 flex gap-2 overflow-x-auto px-4 pb-1 sm:mx-0 sm:flex-wrap sm:px-0"
          >
            {[undefined, ...company].map((name) => (
              <button
                key={name ?? ''}
                type="button"
                aria-pressed={friend === name}
                onClick={() => watchWith(name)}
                className={`${chip} shrink-0`}
              >
                {name ? t('tonight.with', { name }) : t('tonight.alone')}
              </button>
            ))}
          </div>
        )}
        {friend && (
          <p className="text-sm text-[hsl(var(--muted-foreground))]">
            {t('tonight.togetherHint', { name: friend })}
          </p>
        )}
        <div role="group" aria-label={t('tonight.timeAria')} className="flex flex-wrap gap-2">
          {([undefined, 'movie', 'tv'] as const).map((type) => (
            <button
              key={type ?? 'any'}
              type="button"
              aria-pressed={mediaType === type}
              onClick={() => narrow(type, genre)}
              className={chip}
            >
              {t(`tonight.time_${type ?? 'any'}`)}
            </button>
          ))}
        </div>
        {(tonight.data?.genres.length ?? 0) > 0 && (
          <div
            role="group"
            aria-label={t('tonight.genreAria')}
            className="-mx-4 flex gap-2 overflow-x-auto px-4 pb-1 sm:mx-0 sm:flex-wrap sm:px-0"
          >
            {tonight.data?.genres.map((entry) => (
              <button
                key={entry.key}
                type="button"
                aria-pressed={genre === entry.key}
                onClick={() => narrow(mediaType, genre === entry.key ? undefined : entry.key)}
                className={`${chip} shrink-0`}
              >
                {entry.name}
              </button>
            ))}
          </div>
        )}
      </div>

      {tonight.isError ? (
        <div role="alert" className="flex flex-wrap items-center gap-3 text-sm">
          <p>{getApiErrorMessage(tonight.error, t('tonight.error'))}</p>
          <button type="button" onClick={() => void tonight.refetch()} className={chip}>
            {t('calendar.retry')}
          </button>
        </div>
      ) : !tonight.data ? (
        <div className="flex h-40 items-center justify-center" role="status">
          <Loader2 className="h-6 w-6 animate-spin" aria-hidden="true" />
          <span className="sr-only">{t('common.loading')}</span>
        </div>
      ) : picks.length === 0 ? (
        <div className="flex flex-wrap items-center gap-3 text-sm">
          <p className="text-[hsl(var(--muted-foreground))]">
            {t(
              filtered
                ? 'tonight.noneFiltered'
                : friend
                  ? 'tonight.noneTogether'
                  : 'tonight.none',
            )}
          </p>
          {filtered ? (
            <button type="button" onClick={() => narrow(undefined, undefined)} className={chip}>
              {t('tonight.clearFilters')}
            </button>
          ) : (
            <Link to="/search" className={`${chip} inline-flex items-center`}>
              {t('dashboard.startAction')}
            </Link>
          )}
        </div>
      ) : (
        <>
          <ul
            ref={list}
            aria-label={t('tonight.title')}
            aria-busy={tonight.isPlaceholderData}
            className="grid scroll-mt-20 gap-3 aria-busy:opacity-60 lg:grid-cols-3"
          >
            {picks.slice(start, start + ROUND).map((pick) => (
              <Pick
                key={pick.media_id}
                pick={pick}
                friend={friend}
                onDismiss={() => dismiss(pick)}
              />
            ))}
          </ul>
          {picks.length > ROUND && (
            <button
              type="button"
              onClick={showOthers}
              className={`${chip} inline-flex w-full items-center justify-center gap-2 sm:w-auto`}
            >
              <RefreshCw className="h-4 w-4" aria-hidden="true" />
              {t('tonight.others')}
            </button>
          )}
        </>
      )}

      <div aria-live="polite" className="text-sm empty:hidden">
        {dismissal.isError ? (
          <p className="text-[hsl(var(--destructive))]">
            {getApiErrorMessage(dismissal.error, t('tonight.dismissError'))}
          </p>
        ) : last ? (
          <p className="text-[hsl(var(--muted-foreground))]">
            {t('tonight.dismissed', { title: last.title })}{' '}
            <button
              type="button"
              onClick={() => dismiss(last, true)}
              className="min-h-9 font-medium text-[hsl(var(--primary))] hover:underline"
            >
              {t('tonight.undo')}
            </button>
          </p>
        ) : null}
      </div>

      {tonight.data?.has_services === false && picks.length > 0 && (
        <p className="text-sm">
          <Link
            to="/settings#services"
            className="font-medium text-[hsl(var(--primary))] hover:underline"
          >
            {t('tonight.pickServices')}
          </Link>{' '}
          <span className="text-[hsl(var(--muted-foreground))]">{t('tonight.pickServicesWhy')}</span>
        </p>
      )}

      {/* JustWatch attribution is required wherever this data is shown. */}
      {picks.length > 0 && (
        <p className="text-xs text-[hsl(var(--muted-foreground))]">
          {t('watchProviders.attributionPre')}{' '}
          <a
            href="https://www.justwatch.com"
            target="_blank"
            rel="noopener noreferrer"
            className="font-medium text-[hsl(var(--primary))] hover:underline"
          >
            JustWatch
          </a>
          .
        </p>
      )}
    </div>
  );
}

/** Three titles off the member's own list, for the evening nobody wants to
 *  read all of it. Nothing is asked for until the button is pressed, except by
 *  who comes from a friend's profile and has already said what they want. */
export function Tonight({ startWith }: { startWith?: string }) {
  const t = useT();
  const [open, setOpen] = useState(startWith !== undefined);
  const panelId = useId();
  const section = useRef<HTMLElement>(null);
  useEffect(() => {
    if (startWith) section.current?.scrollIntoView({ block: 'start' });
  }, [startWith]);

  return (
    <section
      ref={section}
      className="scroll-mt-20 rounded-xl border border-[hsl(var(--border))] bg-[hsl(var(--card))] p-4"
    >
      <h2>
        <button
          type="button"
          aria-expanded={open}
          aria-controls={open ? panelId : undefined}
          onClick={() => setOpen(!open)}
          className="flex min-h-11 w-full items-center gap-3 text-left text-lg font-semibold"
        >
          <Popcorn className="h-6 w-6 shrink-0 text-[hsl(var(--primary))]" aria-hidden="true" />
          <span className="flex-1">
            {t('tonight.title')}
            {!open && (
              <span className="block text-sm font-normal text-[hsl(var(--muted-foreground))]">
                {t('tonight.hint')}
              </span>
            )}
          </span>
          <ChevronDown
            className={`h-5 w-5 shrink-0 transition-transform ${open ? 'rotate-180' : ''}`}
            aria-hidden="true"
          />
        </button>
      </h2>
      {open && (
        <div id={panelId}>
          <Picks startWith={startWith} />
        </div>
      )}
    </section>
  );
}
