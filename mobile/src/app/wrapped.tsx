import { router } from 'expo-router';
import {
  CalendarRange,
  ChevronLeft,
  ChevronRight,
  Clock3,
  Clapperboard,
  Film,
  Flame,
  Play,
  Sparkles,
  Tv,
} from 'lucide-react-native';
import { useState } from 'react';
import {
  Pressable,
  RefreshControl,
  ScrollView,
  StyleSheet,
  View,
} from 'react-native';
import { SafeAreaView } from 'react-native-safe-area-context';

import { AppText } from '@/components/app-text';
import { Poster } from '@/components/poster';
import { RecapSharePanel, ShareRecapImage } from '@/components/recap-share';
import { RecapStory } from '@/components/recap-story';
import { EmptyState, ErrorState, LoadingState } from '@/components/screen-state';
import { SignedOutRedirect } from '@/components/signed-out-redirect';
import { radius, spacing } from '@/constants/theme';
import { useWrapped } from '@/hooks/use-stats';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import { formatDate } from '@/lib/format';
import { recapYear } from '@/lib/recap';
import { hasLocalSession, useAuthStore } from '@/store/auth';
import type { WrappedStats } from '@/types';

const MIN_YEAR = 1900;

export default function WrappedScreen() {
  const theme = useTheme();
  const t = useT();
  const status = useAuthStore((state) => state.status);
  const hasSession = hasLocalSession(status);
  const currentYear = new Date().getFullYear();
  const [year, setYear] = useState(() => recapYear());
  const [playing, setPlaying] = useState(false);
  const recap = useWrapped(year, hasSession);
  const watched = recap.data && recap.data.total_watches > 0 ? recap.data : null;

  if (!hasSession) return <SignedOutRedirect status={status} />;

  return (
    <SafeAreaView
      style={[styles.safeArea, { backgroundColor: theme.background }]}
      edges={['bottom']}
    >
      <ScrollView
        refreshControl={
          <RefreshControl
            refreshing={recap.isRefetching}
            onRefresh={() => void recap.refetch()}
            tintColor={theme.primary}
            colors={[theme.primary]}
          />
        }
        contentContainerStyle={styles.content}
      >
        <View style={[styles.hero, { backgroundColor: theme.primary }]}>
          <View style={styles.heroTitle}>
            <Sparkles color="#FFFFFF" size={19} />
            <AppText variant="label" style={styles.heroCopy}>
              {t('wrapped.yearInReview')}
            </AppText>
          </View>
          <View style={styles.yearRow}>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={t('wrapped.prevYear')}
              disabled={year <= MIN_YEAR || recap.isFetching}
              onPress={() => setYear((value) => Math.max(MIN_YEAR, value - 1))}
              style={({ pressed }) => [
                styles.yearButton,
                {
                  borderColor: 'rgba(255,255,255,0.55)',
                  opacity: year <= MIN_YEAR || recap.isFetching ? 0.4 : pressed ? 0.7 : 1,
                },
              ]}
            >
              <ChevronLeft color="#FFFFFF" size={21} />
            </Pressable>
            <AppText variant="title" style={styles.heroYear}>
              {year}
            </AppText>
            <Pressable
              accessibilityRole="button"
              accessibilityLabel={t('wrapped.nextYear')}
              disabled={year >= currentYear || recap.isFetching}
              onPress={() => setYear((value) => Math.min(currentYear, value + 1))}
              style={({ pressed }) => [
                styles.yearButton,
                {
                  borderColor: 'rgba(255,255,255,0.55)',
                  opacity: year >= currentYear || recap.isFetching ? 0.4 : pressed ? 0.7 : 1,
                },
              ]}
            >
              <ChevronRight color="#FFFFFF" size={21} />
            </Pressable>
          </View>
          {watched ? (
            <Pressable
              accessibilityRole="button"
              onPress={() => setPlaying(true)}
              style={({ pressed }) => [styles.play, { opacity: pressed ? 0.75 : 1 }]}
            >
              <Play color="#2E1065" fill="#2E1065" size={16} />
              <AppText variant="label" style={styles.playLabel}>
                {t('recap.play')}
              </AppText>
            </Pressable>
          ) : null}
        </View>

        {recap.isLoading ? (
          <LoadingState label={t('wrapped.building')} />
        ) : recap.isError || !recap.data ? (
          <ErrorState
            message={t('wrapped.loadError')}
            onRetry={() => void recap.refetch()}
          />
        ) : recap.data.total_watches === 0 ? (
          <EmptyState
            icon={Clapperboard}
            title={t('wrapped.emptyTitle', { year })}
            message={
              recap.data.backfilled_watches > 0
                ? t('recap.onlyBackfilled', { year })
                : t('wrapped.emptyMessage')
            }
            actionLabel={t('wrapped.openStatistics')}
            onAction={() => router.replace('/statistics')}
          />
        ) : (
          <>
            <RecapSharePanel key={year} year={year} />
            <Recap data={recap.data} />
            {recap.data.backfilled_watches > 0 ? (
              <AppText variant="caption" muted>
                {t('recap.backfilled', { count: recap.data.backfilled_watches })}
              </AppText>
            ) : null}
          </>
        )}
      </ScrollView>
      {playing && watched ? (
        <RecapStory
          recap={watched}
          finale={<ShareRecapImage year={year} />}
          onClose={() => setPlaying(false)}
        />
      ) : null}
    </SafeAreaView>
  );
}

function Recap({ data }: { data: WrappedStats }) {
  const theme = useTheme();
  const t = useT();
  const monthInitials = t('wrapped.monthInitials');
  const maxGenre = Math.max(1, ...data.top_genres.map((entry) => entry.count));
  const maxMonth = Math.max(1, ...data.monthly.map((entry) => entry.count));

  return (
    <>
      <View style={styles.statGrid}>
        <StatTile icon={Sparkles} label={t('wrapped.titles')} value={data.distinct_titles} />
        <StatTile icon={Clock3} label={t('wrapped.hours')} value={Math.round(data.total_hours)} />
        <StatTile icon={Clapperboard} label={t('wrapped.totalPlays')} value={data.total_watches} />
        <StatTile icon={Film} label={t('wrapped.movies')} value={data.movies_watched} />
        <StatTile icon={Tv} label={t('wrapped.episodes')} value={data.episodes_watched} />
        <StatTile
          icon={Flame}
          label={t('wrapped.bestStreak')}
          value={t('wrapped.streakValue', { days: data.longest_streak })}
        />
      </View>

      {data.first_watch && data.last_watch ? (
        <View style={styles.dateRange}>
          <CalendarRange color={theme.mutedText} size={18} />
          <AppText muted style={styles.dateRangeCopy}>
            {t('wrapped.dateRange', {
              from: formatDate(data.first_watch),
              to: formatDate(data.last_watch),
            })}
          </AppText>
        </View>
      ) : null}

      {data.top_shows.length > 0 ? (
        <View style={styles.section}>
          <AppText variant="section">{t('wrapped.mostWatched')}</AppText>
          <ScrollView
            horizontal
            showsHorizontalScrollIndicator={false}
            contentContainerStyle={styles.titles}
          >
            {data.top_shows.map((title) => (
              <Pressable
                key={`${title.media_type}:${title.tmdb_id}`}
                accessibilityRole="button"
                accessibilityLabel={t('wrapped.openTitleAria', {
                  title: title.title,
                  plays: t(title.count === 1 ? 'wrapped.playsOne' : 'wrapped.playsMany', {
                    count: title.count,
                  }),
                })}
                onPress={() =>
                  router.push({
                    pathname: '/media/[id]',
                    params: {
                      id: String(title.tmdb_id),
                      type: title.media_type,
                    },
                  })
                }
                style={({ pressed }) => [
                  styles.titleCard,
                  { opacity: pressed ? 0.7 : 1 },
                ]}
              >
                <Poster path={title.poster_path} width={112} height={168} />
                <AppText variant="label" numberOfLines={2}>
                  {title.title}
                </AppText>
                <AppText variant="caption" muted>
                  {t(title.count === 1 ? 'wrapped.playsOne' : 'wrapped.playsMany', {
                    count: title.count,
                  })}
                </AppText>
              </Pressable>
            ))}
          </ScrollView>
        </View>
      ) : null}

      {data.top_genres.length > 0 ? (
        <View style={styles.section}>
          <AppText variant="section">{t('wrapped.topGenres')}</AppText>
          <View style={styles.genreList}>
            {data.top_genres.map((genre) => (
              <View key={genre.genre} style={styles.genre}>
                <View style={styles.genreLabels}>
                  <AppText variant="label">{genre.genre}</AppText>
                  <AppText variant="caption" muted>
                    {genre.count}
                  </AppText>
                </View>
                <View style={[styles.genreTrack, { backgroundColor: theme.surface }]}>
                  <View
                    style={[
                      styles.genreFill,
                      {
                        backgroundColor: theme.primary,
                        width: `${Math.max(3, (genre.count / maxGenre) * 100)}%`,
                      },
                    ]}
                  />
                </View>
              </View>
            ))}
          </View>
        </View>
      ) : null}

      <View style={styles.section}>
        <AppText variant="section">{t('wrapped.byMonth')}</AppText>
        <View style={styles.months}>
          {data.monthly.map((month, index) => (
            <View
              key={month.month}
              accessible
              accessibilityLabel={t(
                month.count === 1 ? 'wrapped.monthAriaOne' : 'wrapped.monthAriaMany',
                { count: month.count, month: month.month },
              )}
              style={styles.month}
            >
              <View style={styles.monthTrack}>
                <View
                  style={[
                    styles.monthFill,
                    {
                      backgroundColor: theme.primary,
                      height: `${(month.count / maxMonth) * 100}%`,
                    },
                  ]}
                />
              </View>
              <AppText variant="caption" muted style={styles.monthLabel}>
                {monthInitials[index]}
              </AppText>
            </View>
          ))}
        </View>
      </View>
    </>
  );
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
  const theme = useTheme();
  return (
    <View
      style={[
        styles.stat,
        { backgroundColor: theme.elevated, borderColor: theme.border },
      ]}
    >
      <Icon color={theme.primary} size={20} />
      <AppText variant="section">{value}</AppText>
      <AppText variant="caption" muted>
        {label}
      </AppText>
    </View>
  );
}

const styles = StyleSheet.create({
  safeArea: {
    flex: 1,
  },
  content: {
    width: '100%',
    maxWidth: 760,
    alignSelf: 'center',
    padding: spacing.lg,
    paddingBottom: spacing.xxl,
    gap: spacing.xxl,
  },
  hero: {
    gap: spacing.lg,
    borderRadius: radius.lg,
    padding: spacing.xl,
  },
  heroTitle: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.sm,
  },
  heroCopy: {
    color: '#FFFFFF',
  },
  yearRow: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    gap: spacing.md,
  },
  yearButton: {
    width: 44,
    height: 44,
    borderWidth: 1,
    borderRadius: radius.md,
    alignItems: 'center',
    justifyContent: 'center',
  },
  heroYear: {
    color: '#FFFFFF',
  },
  play: {
    minHeight: 46,
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'center',
    gap: spacing.sm,
    borderRadius: 23,
    backgroundColor: '#FFFFFF',
  },
  playLabel: {
    color: '#2E1065',
  },
  statGrid: {
    flexDirection: 'row',
    flexWrap: 'wrap',
    gap: spacing.sm,
  },
  stat: {
    width: '48%',
    minHeight: 106,
    flexGrow: 1,
    justifyContent: 'space-between',
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: radius.lg,
    padding: spacing.md,
  },
  dateRange: {
    flexDirection: 'row',
    alignItems: 'center',
    gap: spacing.sm,
  },
  dateRangeCopy: {
    flex: 1,
    minWidth: 0,
  },
  section: {
    gap: spacing.md,
  },
  titles: {
    gap: spacing.md,
    paddingBottom: spacing.xs,
  },
  titleCard: {
    width: 112,
    gap: spacing.xs,
  },
  genreList: {
    gap: spacing.lg,
  },
  genre: {
    gap: spacing.sm,
  },
  genreLabels: {
    flexDirection: 'row',
    alignItems: 'center',
    justifyContent: 'space-between',
    gap: spacing.md,
  },
  genreTrack: {
    height: 10,
    overflow: 'hidden',
    borderRadius: radius.sm,
  },
  genreFill: {
    height: '100%',
    borderRadius: radius.sm,
  },
  months: {
    height: 132,
    flexDirection: 'row',
    alignItems: 'flex-end',
    gap: spacing.xs,
  },
  month: {
    height: '100%',
    flex: 1,
    alignItems: 'center',
    gap: spacing.xs,
  },
  monthTrack: {
    width: '100%',
    flex: 1,
    justifyContent: 'flex-end',
  },
  monthFill: {
    width: '100%',
    minHeight: 2,
    borderTopLeftRadius: radius.sm,
    borderTopRightRadius: radius.sm,
  },
  monthLabel: {
    fontSize: 10,
  },
});
