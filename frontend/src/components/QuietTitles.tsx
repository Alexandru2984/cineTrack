import { ChevronDown, Pause, Play, Wind, X } from 'lucide-react';
import { useEffect, useId, useState } from 'react';
import { Link } from 'react-router';

import {
  answerQuiet,
  takeBackQuiet,
  useManySaves,
  useQuietTitles,
  type QuietAnswer,
} from '@/hooks/useTracking';
import { useT } from '@/hooks/useT';
import { getApiErrorMessage } from '@/lib/api';
import { ago, getPosterUrl } from '@/lib/utils';
import { useLocaleStore } from '@/store/locale';
import type { QuietItem, QuietResponse } from '@/types';

const ANSWERS = [
  { answer: 'keep', icon: Play },
  { answer: 'on_hold', icon: Pause },
  { answer: 'dropped', icon: X },
] as const;

const button =
  'inline-flex min-h-11 items-center justify-center gap-2 rounded-lg border border-[hsl(var(--border))] px-3 text-sm font-medium transition-colors hover:bg-[hsl(var(--secondary))]';

interface QuestionsProps {
  quiet: QuietResponse;
  /** Asks for the next few. */
  onRunOut: () => void;
  loading: boolean;
}

/** One at a time. A list of ninety with a menu on each row is what is already
 *  below, and nobody goes through it. */
function Questions({ quiet, onRunOut, loading }: QuestionsProps) {
  const t = useT();
  const tag = useLocaleStore((state) => state.locale) === 'ro' ? 'ro-RO' : 'en-US';
  const { saving, refresh } = useManySaves();
  const [total] = useState(quiet.total);
  const [answered, setAnswered] = useState<{ item: QuietItem; answer: QuietAnswer }[]>([]);
  // Taken back, or refused by the server: asked again before the rest.
  const [again, setAgain] = useState<QuietItem[]>([]);
  const [error, setError] = useState<string>();

  const known = new Set(answered.map(({ item }) => item.id));
  const item = [...again, ...quiet.items].find((candidate) => !known.has(candidate.id));
  const last = answered.at(-1);
  const more = quiet.total > quiet.items.length;
  const finished = !item && !more;

  useEffect(() => {
    if (!item && more && !loading) onRunOut();
  }, [item, more, loading, onRunOut]);
  useEffect(() => {
    if (finished) refresh();
  }, [finished, refresh]);

  const askAgain = (back: QuietItem) => {
    setAnswered((list) => list.filter((entry) => entry.item.id !== back.id));
    setAgain((list) => [back, ...list.filter((other) => other.id !== back.id)]);
  };
  const reply = (current: QuietItem, answer: QuietAnswer) => {
    setError(undefined);
    setAnswered((list) => [...list, { item: current, answer }]);
    saving(answerQuiet(current.id, answer)).catch((failure) => {
      askAgain(current);
      setError(getApiErrorMessage(failure, t('quiet.saveError')));
    });
  };
  const undo = ({ item: current, answer }: { item: QuietItem; answer: QuietAnswer }) => {
    setError(undefined);
    askAgain(current);
    saving(takeBackQuiet(current.id, answer)).catch((failure) =>
      setError(getApiErrorMessage(failure, t('quiet.saveError'))),
    );
  };

  return (
    <div className="space-y-4 pt-4">
      {item ? (
        <>
          <div className="flex gap-4">
            <Link
              to={`/media/${item.tmdb_id}?type=${item.media_type}`}
              className="shrink-0"
              tabIndex={-1}
              aria-hidden="true"
            >
              <img
                src={getPosterUrl(item.poster_path, 'w185')}
                alt=""
                className="h-36 w-24 rounded-md bg-[hsl(var(--secondary))] object-cover"
              />
            </Link>
            <div className="min-w-0 flex-1 space-y-1" aria-live="polite">
              <p className="text-xs tabular-nums text-[hsl(var(--muted-foreground))]">
                {t('quiet.progress', {
                  current: Math.min(answered.length + 1, total),
                  total,
                })}
              </p>
              <Link
                to={`/media/${item.tmdb_id}?type=${item.media_type}`}
                className="line-clamp-2 text-lg font-semibold hover:underline"
              >
                {item.title}
              </Link>
              <p className="text-sm text-[hsl(var(--muted-foreground))]">
                {item.last_watched_at
                  ? t('quiet.lastWatched', { when: ago(item.last_watched_at, tag) })
                  : t('quiet.neverStarted', { when: ago(item.added_at, tag) })}
              </p>
              {item.last_watched_at && item.season_number !== null && (
                <p className="text-sm text-[hsl(var(--muted-foreground))]">
                  {t('quiet.next', {
                    episode: `S${String(item.season_number).padStart(2, '0')}E${String(item.episode_number).padStart(2, '0')}`,
                  })}
                </p>
              )}
            </div>
          </div>
          <div
            role="group"
            aria-label={t('quiet.answersFor', { title: item.title })}
            className="grid grid-cols-3 gap-2 sm:flex"
          >
            {ANSWERS.map(({ answer, icon: Icon }) => (
              <button
                key={answer}
                type="button"
                onClick={() => reply(item, answer)}
                className={button}
              >
                <Icon className="hidden h-4 w-4 sm:block" aria-hidden="true" />
                {t(`quiet.${answer}`)}
              </button>
            ))}
          </div>
        </>
      ) : (
        <p role="status" className="text-sm">
          {t(finished ? 'quiet.finished' : 'common.loading')}
        </p>
      )}

      <div aria-live="polite" className="text-sm empty:hidden">
        {error ? (
          <p className="text-[hsl(var(--destructive))]">{error}</p>
        ) : last ? (
          <p className="text-[hsl(var(--muted-foreground))]">
            {t(`quiet.said_${last.answer}`, { title: last.item.title })}{' '}
            <button
              type="button"
              onClick={() => undo(last)}
              className="min-h-9 font-medium text-[hsl(var(--primary))] hover:underline"
            >
              {t('quiet.undo')}
            </button>
          </p>
        ) : null}
      </div>
    </div>
  );
}

/** What is marked as being watched and has not been touched for two months. */
export function QuietTitles() {
  const t = useT();
  const [open, setOpen] = useState(false);
  const panelId = useId();
  const quiet = useQuietTitles();
  const { data, refetch } = quiet;

  if (!data || (data.total === 0 && !open)) return null;
  return (
    <section className="rounded-xl border border-[hsl(var(--border))] bg-[hsl(var(--card))] p-4">
      <h2>
        <button
          type="button"
          aria-expanded={open}
          aria-controls={open ? panelId : undefined}
          onClick={() => setOpen(!open)}
          className="flex min-h-11 w-full items-center gap-3 text-left text-lg font-semibold"
        >
          <Wind className="h-6 w-6 shrink-0 text-[hsl(var(--primary))]" aria-hidden="true" />
          <span className="flex-1">
            {t('quiet.title')}
            {!open && (
              <span className="block text-sm font-normal text-[hsl(var(--muted-foreground))]">
                {data.total === 1 ? t('quiet.hintOne') : t('quiet.hint', { count: data.total })}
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
          <Questions quiet={data} onRunOut={refetch} loading={quiet.isFetching} />
        </div>
      )}
    </section>
  );
}
