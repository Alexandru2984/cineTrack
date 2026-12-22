import { ChevronLeft, ChevronRight, Film, X } from 'lucide-react';
import { useEffect, useRef, useState, type ReactNode } from 'react';

import { useModalDialog } from '@/hooks/useModalDialog';
import { useT } from '@/hooks/useT';
import { formatDay, languageName, partOfDay, weekdayName } from '@/lib/recap';
import { getPosterUrl } from '@/lib/utils';
import { useLocaleStore } from '@/store/locale';
import type { WrappedStats, WrappedTitle } from '@/types';

/** How far a finger has to travel for it to be a swipe and not a tap. */
const SWIPE_PIXELS = 48;

const BACKGROUNDS = [
  'from-violet-700 via-purple-950 to-slate-950',
  'from-fuchsia-700 via-purple-950 to-slate-950',
  'from-indigo-700 via-violet-950 to-slate-950',
  'from-rose-700 via-purple-950 to-slate-950',
];

function Lead({ children }: { children: ReactNode }) {
  return <p className="text-lg font-semibold text-violet-200">{children}</p>;
}

function Big({ children }: { children: ReactNode }) {
  return (
    <p className="break-words text-7xl font-extrabold leading-none tracking-tighter sm:text-8xl">
      {children}
    </p>
  );
}

function Headline({ children }: { children: ReactNode }) {
  return (
    <p className="line-clamp-4 break-words text-4xl font-extrabold leading-tight tracking-tight sm:text-5xl">
      {children}
    </p>
  );
}

function Detail({ children }: { children: ReactNode }) {
  return <p className="text-lg text-white/80">{children}</p>;
}

function StoryPoster({ title, className }: { title: WrappedTitle; className: string }) {
  return (
    <div className={`aspect-[2/3] shrink-0 overflow-hidden rounded-xl bg-violet-900 shadow-2xl ${className}`}>
      {title.poster_path ? (
        <img
          src={getPosterUrl(title.poster_path, 'w342')}
          alt=""
          decoding="async"
          className="h-full w-full object-cover"
        />
      ) : (
        <div className="flex h-full items-center justify-center">
          <Film className="h-1/3 w-1/3 text-white/50" aria-hidden="true" />
        </div>
      )}
    </div>
  );
}

/** One slide per thing worth saying about the year. What a year has nothing to
 *  say about gets no slide, so a quiet one is a short story and not a row of
 *  zeroes. */
function useSlides(
  recap: WrappedStats,
  heading: string,
  finale: ReactNode,
): { key: string; content: ReactNode }[] {
  const t = useT();
  const tag = useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
  const number = (value: number, digits = 0) =>
    value.toLocaleString(tag, { maximumFractionDigits: digits });
  const top = recap.top_shows[0];
  const [genre, ...otherGenres] = recap.top_genres;

  const slides: { key: string; content: ReactNode }[] = [
    {
      key: 'intro',
      content: (
        <>
          <Lead>{heading}</Lead>
          <Big>{recap.year}</Big>
        </>
      ),
    },
    {
      key: 'hours',
      content: (
        <>
          <Lead>{t('recap.hoursLead')}</Lead>
          <Big>{number(Math.round(recap.total_hours))}</Big>
          <Headline>{t('recap.hoursUnit')}</Headline>
          {recap.total_hours >= 48 && (
            <Detail>{t('recap.hoursInDays', { days: number(recap.total_hours / 24, 1) })}</Detail>
          )}
          <Detail>
            {t('recap.moviesAndEpisodes', {
              movies: number(recap.movies_watched),
              episodes: number(recap.episodes_watched),
            })}
          </Detail>
        </>
      ),
    },
  ];

  if (top) {
    slides.push({
      key: 'top',
      content: (
        <>
          <Lead>{t('recap.topLead')}</Lead>
          <StoryPoster title={top} className="w-48 sm:w-56" />
          <Headline>{top.title}</Headline>
          <Detail>
            {top.count === 1
              ? t('wrapped.playsOne')
              : t('wrapped.playsMany', { count: number(top.count) })}
          </Detail>
        </>
      ),
    });
  }
  if (recap.top_shows.length >= 3) {
    slides.push({
      key: 'top-five',
      content: (
        <>
          <Lead>{t('recap.topFiveLead', { count: recap.top_shows.length })}</Lead>
          <ol className="w-full space-y-3 text-left">
            {recap.top_shows.map((title, index) => (
              <li key={`${title.media_type}-${title.tmdb_id}`} className="flex items-center gap-4">
                <span className="w-8 shrink-0 text-right text-3xl font-extrabold text-violet-300">
                  {index + 1}
                </span>
                <StoryPoster title={title} className="w-14" />
                <span className="line-clamp-2 min-w-0 text-lg font-semibold">{title.title}</span>
              </li>
            ))}
          </ol>
        </>
      ),
    });
  }
  if (genre) {
    slides.push({
      key: 'genre',
      content: (
        <>
          <Lead>{t('recap.genreLead')}</Lead>
          <Headline>{genre.genre}</Headline>
          {otherGenres.length > 0 && (
            <Detail>
              {t('recap.genreRest', {
                genres: otherGenres.slice(0, 3).map((entry) => entry.genre).join(', '),
              })}
            </Detail>
          )}
        </>
      ),
    });
  }
  if (recap.busiest_day) {
    slides.push({
      key: 'busiest',
      content: (
        <>
          <Lead>{t('recap.busiestLead')}</Lead>
          <Headline>{formatDay(recap.busiest_day.date, tag)}</Headline>
          <Detail>{t('recap.busiestDetail', { count: number(recap.busiest_day.count) })}</Detail>
          <Detail>{t('recap.hoursValue', { hours: number(recap.busiest_day.hours, 1) })}</Detail>
        </>
      ),
    });
  }
  if (recap.peak_weekday !== null && recap.peak_hour !== null) {
    slides.push({
      key: 'habit',
      content: (
        <>
          <Lead>{t('recap.habitLead')}</Lead>
          <Headline>{t(`recap.${partOfDay(recap.peak_hour)}`)}</Headline>
          <Detail>
            <span className="inline-block first-letter:uppercase">
              {t('recap.habitDetail', {
                weekday: weekdayName(recap.peak_weekday, tag),
                hour: `${String(recap.peak_hour).padStart(2, '0')}:00`,
              })}
            </span>
          </Detail>
        </>
      ),
    });
  }
  if (recap.language_count >= 2) {
    slides.push({
      key: 'languages',
      content: (
        <>
          <Lead>{t('recap.languagesLead')}</Lead>
          <Big>{number(recap.language_count)}</Big>
          <Headline>{t('recap.languagesUnit')}</Headline>
          <Detail>{recap.languages.map((entry) => languageName(entry.code, tag)).join(', ')}</Detail>
        </>
      ),
    });
  }
  if (recap.longest_streak >= 2) {
    slides.push({
      key: 'streak',
      content: (
        <>
          <Lead>{t('recap.streakLead')}</Lead>
          <Big>{number(recap.longest_streak)}</Big>
          <Headline>{t('recap.streakUnit')}</Headline>
          {recap.shows_completed > 0 && (
            <Detail>{t('recap.showsCompleted', { count: number(recap.shows_completed) })}</Detail>
          )}
        </>
      ),
    });
  }
  slides.push({
    key: 'finale',
    content: (
      <>
        <Lead>{t('recap.finaleLead', { year: recap.year })}</Lead>
        <div className="flex items-center justify-center -space-x-8">
          {recap.top_shows.slice(0, 3).map((title, index) => (
            <StoryPoster
              key={`${title.media_type}-${title.tmdb_id}`}
              title={title}
              className={`relative w-28 ${['z-20', 'z-10', ''][index]}`}
            />
          ))}
        </div>
        <dl className="flex w-full justify-around">
          {(
            [
              ['recap.hoursUnit', Math.round(recap.total_hours)],
              ['recap.titles', recap.distinct_titles],
              ['recap.episodes', recap.episodes_watched],
            ] as const
          ).map(([label, value]) => (
            <div key={label} className="flex flex-col-reverse">
              <dt className="text-sm text-violet-200">{t(label)}</dt>
              <dd className="text-3xl font-extrabold tracking-tight">{number(value)}</dd>
            </div>
          ))}
        </dl>
        {finale}
      </>
    ),
  });
  return slides;
}

/**
 * The recap told one thing at a time, over the whole screen.
 *
 * It moves only when asked to: by a tap, a swipe, a button, or the arrow keys. Stories elsewhere run on a timer, which leaves a slow reader behind and
 * needs a pause control to be usable at all.
 */
export function RecapStory({
  recap,
  heading,
  finale,
  onClose,
}: {
  recap: WrappedStats;
  heading: string;
  /** What the last slide asks for: to share it, or to make one's own. */
  finale: ReactNode;
  onClose: () => void;
}) {
  const t = useT();
  const dialogRef = useRef<HTMLDivElement>(null);
  const touchStart = useRef<number | null>(null);
  const slides = useSlides(recap, heading, finale);
  const [index, setIndex] = useState(0);
  const last = slides.length - 1;
  const current = Math.min(index, last);

  const move = (step: number) => setIndex(Math.max(0, Math.min(last, current + step)));

  useModalDialog(dialogRef, onClose);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === 'ArrowRight') setIndex((value) => Math.min(last, value + 1));
      if (event.key === 'ArrowLeft') setIndex((value) => Math.max(0, value - 1));
    };
    document.addEventListener('keydown', onKeyDown);
    return () => document.removeEventListener('keydown', onKeyDown);
  }, [last]);

  return (
    <div
      ref={dialogRef}
      role="dialog"
      aria-modal="true"
      aria-label={t('recap.storyLabel', { year: recap.year })}
      tabIndex={-1}
      className={`fixed inset-0 z-[90] flex flex-col bg-gradient-to-br text-white ${BACKGROUNDS[current % BACKGROUNDS.length]}`}
      onTouchStart={(event) => {
        touchStart.current = event.touches[0].clientX;
      }}
      onTouchEnd={(event) => {
        if (touchStart.current === null) return;
        const travelled = event.changedTouches[0].clientX - touchStart.current;
        touchStart.current = null;
        if (Math.abs(travelled) >= SWIPE_PIXELS) move(travelled < 0 ? 1 : -1);
      }}
    >
      <div className="z-10 mx-auto w-full max-w-lg px-4 pt-[calc(0.75rem+env(safe-area-inset-top))]">
        <div className="flex gap-1" aria-hidden="true">
          {slides.map((slide, position) => (
            <span
              key={slide.key}
              className={`h-1 flex-1 rounded-full transition-colors ${
                position <= current ? 'bg-white' : 'bg-white/30'
              }`}
            />
          ))}
        </div>
        <div className="mt-2 flex justify-end">
          <button
            type="button"
            onClick={onClose}
            aria-label={t('recap.close')}
            className="flex h-11 w-11 items-center justify-center rounded-full hover:bg-white/15"
          >
            <X className="h-6 w-6" aria-hidden="true" />
          </button>
        </div>
      </div>

      <div
        className="flex min-h-0 flex-1 overflow-y-auto"
        onClick={(event) => {
          // The left third goes back, the rest goes on, as in every other story.
          // The buttons below do the same for a keyboard or a screen reader.
          if ((event.target as Element).closest('a, button')) return;
          move(event.clientX < window.innerWidth / 3 ? -1 : 1);
        }}
      >
        <div
          key={slides[current].key}
          aria-live="polite"
          className="recap-in m-auto flex w-full max-w-lg flex-col items-center gap-5 px-6 py-4 text-center"
        >
          {slides[current].content}
        </div>
      </div>

      <div className="z-10 mx-auto flex w-full max-w-lg items-center justify-between px-4 pb-[calc(1rem+env(safe-area-inset-bottom))]">
        <button
          type="button"
          onClick={() => move(-1)}
          disabled={current === 0}
          aria-label={t('recap.previous')}
          className="flex h-12 w-12 items-center justify-center rounded-full bg-white/15 hover:bg-white/25 disabled:invisible"
        >
          <ChevronLeft className="h-6 w-6" aria-hidden="true" />
        </button>
        <span className="text-sm text-white/70">
          {t('recap.progress', { current: current + 1, total: slides.length })}
        </span>
        <button
          type="button"
          onClick={() => move(1)}
          disabled={current === last}
          aria-label={t('recap.next')}
          className="flex h-12 w-12 items-center justify-center rounded-full bg-white/15 hover:bg-white/25 disabled:invisible"
        >
          <ChevronRight className="h-6 w-6" aria-hidden="true" />
        </button>
      </div>
    </div>
  );
}
