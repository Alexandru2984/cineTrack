import { Link } from 'react-router';
import { MonitorPlay, User } from 'lucide-react';
import { LoadingSpinner } from '@/components/LoadingSpinner';
import { formatDateTime, getPosterUrl } from '@/lib/utils';
import { useT } from '@/hooks/useT';
import type { AppNotification } from '@/types';

type Translate = (key: string, params?: Record<string, string | number>) => string;

interface NotificationListProps {
  items?: AppNotification[];
  isLoading?: boolean;
  isError?: boolean;
  compact?: boolean;
  emptyMessage?: string;
  onRead?: (id: string) => void;
  onNavigate?: () => void;
}

function notificationAction(t: Translate, notification: AppNotification): string {
  switch (notification.kind) {
    case 'follow_request':
      return t('notifications.actionFollowRequest');
    case 'follow_accepted':
      return t('notifications.actionFollowAccepted');
    case 'new_follower':
      return t('notifications.actionNewFollower');
    case 'now_streaming':
      return t('notifications.nowStreaming', { service: notification.service });
  }
}

function notificationDestination(notification: AppNotification): string {
  if (notification.kind === 'now_streaming') {
    return `/media/${notification.tmdb_id}?type=${notification.media_type}`;
  }
  if (notification.kind === 'follow_request') return '/settings#follow-requests';
  return `/profile/${encodeURIComponent(notification.actor_username)}`;
}

export function NotificationList({
  items,
  isLoading = false,
  isError = false,
  compact = false,
  emptyMessage,
  onRead,
  onNavigate,
}: NotificationListProps) {
  const t = useT();
  if (isLoading) return <LoadingSpinner />;

  if (isError) {
    return (
      <p className="px-4 py-6 text-sm text-[hsl(var(--destructive))]" role="alert">
        {t('notifications.listLoadError')}
      </p>
    );
  }

  if (!items?.length) {
    return (
      <p className="px-4 py-6 text-sm text-[hsl(var(--muted-foreground))]">
        {emptyMessage ?? t('notifications.emptyDefault')}
      </p>
    );
  }

  return (
    <div className="divide-y divide-[hsl(var(--border))]">
      {items.map((notification) => {
        const isUnread = notification.read_at === null;
        const aboutTitle = notification.kind === 'now_streaming';
        const picture = aboutTitle
          ? notification.poster_path && getPosterUrl(notification.poster_path, 'w185')
          : notification.actor_avatar_url;
        const Placeholder = aboutTitle ? MonitorPlay : User;
        return (
          <Link
            key={notification.id}
            to={notificationDestination(notification)}
            onClick={() => {
              if (isUnread) onRead?.(notification.id);
              onNavigate?.();
            }}
            className={`relative flex min-w-0 gap-3 transition-colors hover:bg-[hsl(var(--accent))]/60 ${
              compact ? 'px-4 py-3' : 'px-3 py-4 sm:px-4'
            } ${isUnread ? 'bg-[hsl(var(--accent))]/35' : ''}`}
          >
            <span
              className={`flex shrink-0 items-center justify-center overflow-hidden bg-[hsl(var(--muted))] ${
                aboutTitle
                  ? `rounded ${compact ? 'h-12 w-9' : 'h-16 w-11'}`
                  : `rounded-full ${compact ? 'h-9 w-9' : 'h-11 w-11'}`
              }`}
            >
              {picture ? (
                <img
                  src={picture}
                  alt=""
                  className="h-full w-full object-cover"
                  loading="lazy"
                  decoding="async"
                />
              ) : (
                <Placeholder
                  className="h-5 w-5 text-[hsl(var(--muted-foreground))]"
                  aria-hidden="true"
                />
              )}
            </span>

            <span className="min-w-0 flex-1 self-center">
              <span className="block text-sm leading-5">
                <span className="break-words font-semibold">
                  {aboutTitle ? notification.title : notification.actor_username}
                </span>{' '}
                <span className="text-[hsl(var(--muted-foreground))]">
                  {notificationAction(t, notification)}
                </span>
              </span>
              <time
                dateTime={notification.created_at}
                className="mt-1 block text-xs text-[hsl(var(--muted-foreground))]"
              >
                {formatDateTime(notification.created_at)}
              </time>
            </span>

            {isUnread && (
              <span
                className="mt-2 h-2 w-2 shrink-0 rounded-full bg-[hsl(var(--primary))]"
                aria-label={t('notifications.unread')}
              />
            )}
          </Link>
        );
      })}
    </div>
  );
}
