import { Image } from 'expo-image';
import { router } from 'expo-router';
import { ChevronDown, ChevronUp, Popcorn, RefreshCw, X } from 'lucide-react-native';
import { useState } from 'react';
import { Linking, Pressable, ScrollView, StyleSheet, View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { Chip } from '@/components/chip';
import { imageUrl, Poster } from '@/components/poster';
import { ErrorState, LoadingState } from '@/components/screen-state';
import { radius, spacing } from '@/constants/theme';
import { useDismissRecommendation, useTonight, useWatchProviders } from '@/hooks/use-media';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { episodeCode, formatRuntime, getFormatLocaleTag } from '@/lib/format';
import { getErrorMessage } from '@/lib/http';
import { elapsedLabel } from '@/lib/up-next';
import type { MediaType, TonightPick, WatchProviderEntry } from '@/types';

const ROUND = 3;
const MAX_LOGOS = 3;

function Logos({ providers }: { providers: WatchProviderEntry[] }) {
  return (
    <>
      {providers.slice(0, MAX_LOGOS).map((provider) => {
        const logo = imageUrl(provider.logo_path, 'w92');
        return logo ? (
          <Image
            key={provider.provider_id}
            accessible
            accessibilityLabel={provider.name}
            source={{ uri: logo }}
            style={styles.logo}
          />
        ) : (
          <AppText key={provider.provider_id} variant="caption">
            {provider.name}
          </AppText>
        );
      })}
      {providers.length > MAX_LOGOS ? (
        <AppText variant="caption" muted>
          +{providers.length - MAX_LOGOS}
        </AppText>
      ) : null}
    </>
  );
}

/** Where to watch it, small: the title's own page has the whole list. */
function Providers({ pick }: { pick: TonightPick }) {
  const t = useT();
  const { data } = useWatchProviders(String(pick.tmdb_id), pick.media_type);
  if (!data) return <View style={styles.providers} />;

  const paid = [...data.rent, ...data.buy].filter(
    (entry, index, all) =>
      all.findIndex((other) => other.provider_id === entry.provider_id) === index,
  );
  const providers = data.stream.length > 0 ? data.stream : paid;
  if (providers.length === 0) {
    return (
      <AppText variant="caption" muted>
        {t('tonight.nowhere', { region: data.region })}
      </AppText>
    );
  }
  return (
    <View style={styles.providers}>
      <AppText variant="caption" muted>
        {t(data.stream.length > 0 ? 'tonight.streamOn' : 'tonight.payOn')}
      </AppText>
      <Logos providers={providers} />
    </View>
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
  const theme = useTheme();
  const t = useT();
  const { reason, next_episode: next } = pick;

  const about = [
    next
      ? episodeCode(next.season_number, next.episode_number)
      : t(pick.media_type === 'tv' ? 'tonight.newSeries' : 'tonight.film'),
    formatRuntime(pick.runtime_minutes),
    pick.release_date?.slice(0, 4),
  ];
  const why = () => {
    switch (reason.kind) {
      case 'next_episode':
        return t('tonight.whyNext', { when: next ? elapsedLabel(t, next.last_watched_at) : '' });
      case 'taste':
        return t('tonight.whyTaste', { genres: reason.genres.join(', ') });
      case 'well_rated':
        return t('tonight.whyRated', { rating: pick.vote_average?.toFixed(1) ?? '' });
      case 'on_list':
        return t('tonight.whyListed', {
          when: new Intl.DateTimeFormat(getFormatLocaleTag(), {
            month: 'long',
            year: 'numeric',
          }).format(new Date(pick.added_at)),
        });
      case 'on_both':
        return t(next ? 'tonight.whySamePlace' : 'tonight.whyBoth');
      case 'new_to_friend':
        return t('tonight.whyNewToFriend', { name: friend ?? '' });
    }
  };

  return (
    <View style={[styles.pick, { borderColor: theme.border, backgroundColor: theme.elevated }]}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('mediaCard.open', { title: pick.title })}
        onPress={() =>
          router.push({
            pathname: '/media/[id]',
            params: { id: String(pick.tmdb_id), type: pick.media_type },
          })
        }
        style={({ pressed }) => [styles.pickBody, { opacity: pressed ? 0.75 : 1 }]}
      >
        <Poster path={pick.poster_path} width={84} height={126} />
        <View style={styles.pickCopy}>
          <AppText variant="label" numberOfLines={2}>
            {pick.title}
          </AppText>
          <AppText variant="caption" muted>
            {about.filter(Boolean).join(' · ')}
          </AppText>
          <AppText variant="caption" numberOfLines={2}>
            {why()}
          </AppText>
          {pick.services.length > 0 ? (
            <View style={styles.providers}>
              <AppText variant="caption">{t('tonight.haveOn')}</AppText>
              <Logos providers={pick.services} />
            </View>
          ) : (
            <Providers pick={pick} />
          )}
        </View>
      </Pressable>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('home.notInterestedFor', { title: pick.title })}
        onPress={onDismiss}
        style={({ pressed }) => [styles.dismiss, { opacity: pressed ? 0.6 : 1 }]}
      >
        <X color={theme.mutedText} size={15} />
        <AppText variant="caption" muted>
          {t('home.notInterested')}
        </AppText>
      </Pressable>
    </View>
  );
}

function Picks({ startWith }: { startWith?: string }) {
  const theme = useTheme();
  const t = useT();
  const [mediaType, setMediaType] = useState<MediaType>();
  const [genre, setGenre] = useState<string>();
  const [friend, setFriend] = useState(startWith);
  const [round, setRound] = useState(0);
  const [dismissed, setDismissed] = useState<TonightPick[]>([]);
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
    <View style={styles.panel}>
      {company.length > 0 ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={styles.genres}
        >
          {[undefined, ...company].map((name) => (
            <Chip
              key={name ?? ''}
              label={name ? t('tonight.with', { name }) : t('tonight.alone')}
              selected={friend === name}
              onPress={() => watchWith(name)}
            />
          ))}
        </ScrollView>
      ) : null}
      {friend ? (
        <AppText variant="caption" muted>
          {t('tonight.togetherHint', { name: friend })}
        </AppText>
      ) : null}
      <View style={styles.chips}>
        {([undefined, 'movie', 'tv'] as const).map((type) => (
          <Chip
            key={type ?? 'any'}
            label={t(`tonight.time_${type ?? 'any'}`)}
            selected={mediaType === type}
            onPress={() => narrow(type, genre)}
          />
        ))}
      </View>
      {tonight.data?.genres.length ? (
        <ScrollView
          horizontal
          showsHorizontalScrollIndicator={false}
          contentContainerStyle={styles.genres}
        >
          {tonight.data.genres.map((entry) => (
            <Chip
              key={entry.key}
              label={entry.name}
              selected={genre === entry.key}
              onPress={() => narrow(mediaType, genre === entry.key ? undefined : entry.key)}
            />
          ))}
        </ScrollView>
      ) : null}

      {tonight.isError ? (
        <ErrorState
          message={getErrorMessage(tonight.error, t('tonight.error'))}
          onRetry={() => void tonight.refetch()}
        />
      ) : !tonight.data ? (
        <LoadingState />
      ) : picks.length === 0 ? (
        <View style={styles.empty}>
          <AppText muted>
            {t(
              filtered
                ? 'tonight.noneFiltered'
                : friend
                  ? 'tonight.noneTogether'
                  : 'tonight.none',
            )}
          </AppText>
          <AppButton
            label={t(filtered ? 'tonight.clearFilters' : 'home.onboardingSearch')}
            variant="secondary"
            compact
            onPress={() =>
              filtered ? narrow(undefined, undefined) : router.push('/(tabs)/search')
            }
          />
        </View>
      ) : (
        <View style={[styles.picks, { opacity: tonight.isPlaceholderData ? 0.6 : 1 }]}>
          {picks.slice(start, start + ROUND).map((pick) => (
            <Pick
              key={pick.media_id}
              pick={pick}
              friend={friend}
              onDismiss={() => dismiss(pick)}
            />
          ))}
          {picks.length > ROUND ? (
            <AppButton
              label={t('tonight.others')}
              variant="secondary"
              icon={<RefreshCw color={theme.mutedText} size={17} />}
              onPress={() => setRound(start / ROUND + 1)}
            />
          ) : null}
        </View>
      )}

      {dismissal.isError ? (
        <AppText accessibilityLiveRegion="polite" variant="caption" style={{ color: theme.danger }}>
          {getErrorMessage(dismissal.error, t('tonight.dismissError'))}
        </AppText>
      ) : last ? (
        <View accessibilityLiveRegion="polite" style={styles.undo}>
          <AppText variant="caption" muted style={styles.undoCopy}>
            {t('tonight.dismissed', { title: last.title })}
          </AppText>
          <AppButton
            label={t('tonight.undo')}
            variant="secondary"
            compact
            onPress={() => dismiss(last, true)}
          />
        </View>
      ) : null}

      {tonight.data?.has_services === false && picks.length > 0 ? (
        <Pressable
          accessibilityRole="link"
          onPress={() => router.push('/settings')}
          style={({ pressed }) => [styles.pickServices, { opacity: pressed ? 0.6 : 1 }]}
        >
          <AppText variant="caption" muted>
            <AppText variant="caption" style={{ color: theme.primary }}>
              {t('tonight.pickServices')}
            </AppText>{' '}
            {t('tonight.pickServicesWhy')}
          </AppText>
        </Pressable>
      ) : null}

      {/* JustWatch attribution is required wherever this data is shown. */}
      {picks.length > 0 ? (
        <Pressable
          accessibilityRole="link"
          onPress={() => void Linking.openURL('https://www.justwatch.com').catch(() => undefined)}
        >
          <AppText variant="caption" muted>
            {t('watchProviders.attributionPre')}{' '}
            <AppText variant="caption" style={{ color: theme.primary }}>
              JustWatch
            </AppText>
            .
          </AppText>
        </Pressable>
      ) : null}
    </View>
  );
}

/** Three titles off the member's own list, for the evening nobody wants to
 *  read all of it. Nothing is asked for until the button is pressed, except by
 *  who comes from a friend's profile and has already said what they want. */
export function Tonight({ startWith }: { startWith?: string }) {
  const theme = useTheme();
  const t = useT();
  const [open, setOpen] = useState(startWith !== undefined);
  const Chevron = open ? ChevronUp : ChevronDown;

  return (
    <View style={[styles.card, { borderColor: theme.primary, backgroundColor: theme.elevated }]}>
      <Pressable
        accessibilityRole="button"
        accessibilityLabel={t('tonight.title')}
        accessibilityState={{ expanded: open }}
        onPress={() => setOpen(!open)}
        style={({ pressed }) => [styles.toggle, { opacity: pressed ? 0.7 : 1 }]}
      >
        <Popcorn color={theme.primary} size={24} />
        <View style={styles.toggleCopy}>
          <AppText variant="section">{t('tonight.title')}</AppText>
          {open ? null : (
            <AppText variant="caption" muted>
              {t('tonight.hint')}
            </AppText>
          )}
        </View>
        <Chevron color={theme.mutedText} size={20} />
      </Pressable>
      {open ? <Picks startWith={startWith} /> : null}
    </View>
  );
}

const styles = StyleSheet.create({
  card: { borderWidth: 1, borderRadius: radius.lg, padding: spacing.lg },
  toggle: { minHeight: 44, flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  toggleCopy: { flex: 1 },
  panel: { gap: spacing.md, paddingTop: spacing.md },
  chips: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm },
  genres: { gap: spacing.sm },
  empty: { alignItems: 'flex-start', gap: spacing.md },
  picks: { gap: spacing.md },
  pick: { borderWidth: 1, borderRadius: radius.lg, padding: spacing.md },
  pickBody: { flexDirection: 'row', gap: spacing.md },
  pickCopy: { flex: 1, gap: spacing.xs },
  providers: {
    minHeight: 28,
    flexDirection: 'row',
    flexWrap: 'wrap',
    alignItems: 'center',
    gap: spacing.xs + 2,
  },
  logo: { width: 28, height: 28, borderRadius: radius.md },
  dismiss: {
    minHeight: 44,
    flexDirection: 'row',
    alignItems: 'center',
    alignSelf: 'flex-start',
    gap: spacing.xs,
    marginBottom: -spacing.sm,
  },
  pickServices: { minHeight: 44, justifyContent: 'center' },
  undo: { flexDirection: 'row', alignItems: 'center', gap: spacing.md },
  undoCopy: { flex: 1 },
});
