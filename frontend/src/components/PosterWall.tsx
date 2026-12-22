import { Bookmark, Check, ChevronDown, Loader2, Sparkles } from 'lucide-react';
import { useId, useRef, useState } from 'react';
import { Link } from 'react-router';

import { useWellKnown } from '@/hooks/useMedia';
import { markTitle, unmarkTitle, useManySaves } from '@/hooks/useTracking';
import { useT } from '@/hooks/useT';
import { getApiErrorMessage } from '@/lib/api';
import { getPosterUrl } from '@/lib/utils';
import type { TmdbSearchResult } from '@/types';

const PAGE = 24;

type Mark = { as: 'seen' | 'want'; id?: string };

const chip =
  'min-h-10 rounded-full border px-3 text-sm font-medium transition-colors aria-pressed:border-[hsl(var(--primary))] aria-pressed:bg-[hsl(var(--primary))] aria-pressed:text-[hsl(var(--primary-foreground))] border-[hsl(var(--border))] hover:bg-[hsl(var(--secondary))] sm:px-4';

const keyOf = (title: TmdbSearchResult) => `${title.media_type}:${title.id}`;

function Posters({ onDone }: { onDone: () => void }) {
  const t = useT();
  const wall = useWellKnown();
  const { saving } = useManySaves();
  const [as, setAs] = useState<Mark['as']>('seen');
  const [marks, setMarks] = useState<Record<string, Mark>>({});
  const [busy, setBusy] = useState<Record<string, boolean>>({});
  const [shown, setShown] = useState(PAGE);
  const [error, setError] = useState<string>();

  const titles = wall.data ?? [];
  const count = Object.keys(marks).length;

  /** The mark is there at once; the answer only confirms it. */
  const tap = async (title: TmdbSearchResult, name: string) => {
    const key = keyOf(title);
    if (busy[key]) return;
    const before = marks[key];
    const put = (mark?: Mark) =>
      setMarks((all) => {
        const next = { ...all };
        if (mark) next[key] = mark;
        else delete next[key];
        return next;
      });
    setError(undefined);
    setBusy((all) => ({ ...all, [key]: true }));
    put(before ? undefined : { as });
    try {
      if (before?.id) {
        await saving(unmarkTitle(before.id));
      } else {
        const target = {
          tmdb_id: title.id,
          media_type: title.media_type === 'tv' ? ('tv' as const) : ('movie' as const),
        };
        put({ as, id: (await saving(markTitle(target, as))).id });
      }
    } catch (failure) {
      put(before);
      setError(getApiErrorMessage(failure, t('wall.saveError', { title: name })));
    } finally {
      setBusy((all) => ({ ...all, [key]: false }));
    }
  };

  if (wall.isError) {
    return (
      <div role="alert" className="flex flex-wrap items-center gap-3 pt-4 text-sm">
        <p>{getApiErrorMessage(wall.error, t('wall.loadError'))}</p>
        <button type="button" onClick={() => void wall.refetch()} className={chip}>
          {t('calendar.retry')}
        </button>
      </div>
    );
  }
  if (!wall.data) {
    return (
      <div className="flex h-40 items-center justify-center" role="status">
        <Loader2 className="h-6 w-6 animate-spin" aria-hidden="true" />
        <span className="sr-only">{t('common.loading')}</span>
      </div>
    );
  }
  return (
    <div className="space-y-4">
      <p className="max-w-prose text-sm text-[hsl(var(--muted-foreground))]">{t('wall.intro')}</p>
      {titles.length > 0 ? (
        <>
          {/* Stays in reach: the last posters are several screens down on a phone. */}
          <div className="sticky top-[calc(3.5rem+env(safe-area-inset-top))] z-10 -mx-4 flex flex-wrap items-center gap-2 bg-[hsl(var(--card))] px-4 py-2">
            <div role="group" aria-label={t('wall.modeAria')} className="flex flex-1 flex-wrap gap-2">
              {(['seen', 'want'] as const).map((mode) => (
                <button
                  key={mode}
                  type="button"
                  aria-pressed={as === mode}
                  onClick={() => setAs(mode)}
                  className={chip}
                >
                  {t(`wall.${mode}`)}
                </button>
              ))}
            </div>
            {count > 0 && (
              <button type="button" onClick={onDone} className={chip}>
                {t('wall.done')}
              </button>
            )}
          </div>
          <ul
            aria-label={t('wall.title')}
            className="grid grid-cols-3 gap-2 sm:grid-cols-5 sm:gap-3 lg:grid-cols-8"
          >
            {titles.slice(0, shown).map((title) => {
              const key = keyOf(title);
              const mark = marks[key];
              const name = title.title ?? title.name ?? '';
              return (
                <li key={key}>
                  <button
                    type="button"
                    aria-pressed={mark !== undefined}
                    aria-label={mark ? `${name}, ${t(`wall.marked_${mark.as}`)}` : name}
                    onClick={() => void tap(title, name)}
                    className="group block w-full text-left"
                  >
                    <span className="relative block overflow-hidden rounded-md ring-[hsl(var(--primary))] group-aria-pressed:ring-2">
                      <img
                        src={getPosterUrl(title.poster_path ?? null, 'w185')}
                        alt=""
                        loading="lazy"
                        className="aspect-[2/3] w-full bg-[hsl(var(--secondary))] object-cover transition-opacity group-aria-pressed:opacity-50"
                      />
                      {mark && (
                        <span className="absolute inset-0 flex items-center justify-center">
                          <span className="rounded-full bg-[hsl(var(--primary))] p-2 text-[hsl(var(--primary-foreground))]">
                            {mark.as === 'seen' ? (
                              <Check className="h-6 w-6" strokeWidth={3} aria-hidden="true" />
                            ) : (
                              <Bookmark className="h-6 w-6" aria-hidden="true" />
                            )}
                          </span>
                        </span>
                      )}
                    </span>
                    <span className="mt-1 block truncate text-xs">{name}</span>
                  </button>
                </li>
              );
            })}
          </ul>
        </>
      ) : (
        <p className="text-sm">{t('wall.empty')}</p>
      )}

      <p role="alert" className="text-sm text-[hsl(var(--destructive))] empty:hidden">
        {error}
      </p>

      <div className="flex flex-wrap items-center gap-x-5 gap-y-2 text-sm">
        {shown < titles.length && (
          <button type="button" onClick={() => setShown(shown + PAGE)} className={chip}>
            {t('wall.more')}
          </button>
        )}
        <Link
          to="/search"
          className="inline-flex min-h-10 items-center font-medium text-[hsl(var(--primary))] hover:underline"
        >
          {t('wall.search')}
        </Link>
        <Link
          to="/settings#import"
          className="inline-flex min-h-10 items-center font-medium text-[hsl(var(--primary))] hover:underline"
        >
          {t('wall.import')}
        </Link>
      </div>
    </div>
  );
}

/** Well-known posters to tap. Searching for thirty films one by one is what
 *  most new accounts never did. */
export function PosterWall({ startOpen }: { startOpen: boolean }) {
  const t = useT();
  const [open, setOpen] = useState(startOpen);
  const panelId = useId();
  const card = useRef<HTMLElement>(null);
  const done = () => {
    setOpen(false);
    // The posters go, and with them the place on the page: back to the top of it.
    if ((card.current?.getBoundingClientRect().top ?? 0) < 0) window.scrollTo(0, 0);
  };

  return (
    <section
      ref={card}
      className="rounded-xl border border-[hsl(var(--border))] bg-[hsl(var(--card))] p-4"
    >
      <h2>
        <button
          type="button"
          aria-expanded={open}
          aria-controls={open ? panelId : undefined}
          onClick={() => setOpen(!open)}
          className="flex min-h-11 w-full items-center gap-3 text-left text-lg font-semibold"
        >
          <Sparkles className="h-6 w-6 shrink-0 text-[hsl(var(--primary))]" aria-hidden="true" />
          <span className="flex-1">
            {t('wall.title')}
            {!open && (
              <span className="block text-sm font-normal text-[hsl(var(--muted-foreground))]">
                {t('wall.hint')}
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
          <Posters onDone={done} />
        </div>
      )}
    </section>
  );
}
