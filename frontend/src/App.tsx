import { lazy, Suspense, useEffect } from 'react';
import { Routes, Route, Navigate, useLocation, useParams } from 'react-router';
import { Loader2 } from 'lucide-react';
import { useAuthStore } from '@/store/auth';
import { bootstrapSession } from '@/lib/api';
import { Navbar } from '@/components/Navbar';
import { ErrorBoundary } from '@/components/ErrorBoundary';
import { MobileTabBar } from '@/components/MobileTabBar';
import { EventStream } from '@/components/EventStream';
import { useEncryptionSession } from '@/hooks/useEncryption';
import { EmailVerificationBanner } from '@/components/EmailVerificationBanner';
import { TermsAcceptanceGate } from '@/components/TermsAcceptanceGate';
import { loginPathFor, publicTitlePath, safeReturnTo } from '@/lib/navigation';
import { useLocaleStore } from '@/store/locale';
import { useCanonicalUrl } from '@/hooks/useCanonicalUrl';

const LoginPage = lazy(() => import('@/pages/Login'));
const RegisterPage = lazy(() => import('@/pages/Register'));
const ForgotPasswordPage = lazy(() => import('@/pages/ForgotPassword'));
const ResetPasswordPage = lazy(() => import('@/pages/ResetPassword'));
const VerifyEmailPage = lazy(() => import('@/pages/VerifyEmail'));
const ConfirmEmailChangePage = lazy(() => import('@/pages/ConfirmEmailChange'));
const Dashboard = lazy(() => import('@/pages/Dashboard'));
const SearchPage = lazy(() => import('@/pages/Search'));
const CalendarPage = lazy(() => import('@/pages/Calendar'));
const MediaDetail = lazy(() => import('@/pages/MediaDetail'));
const EpisodeDetailPage = lazy(() => import('@/pages/EpisodeDetail'));
const TrackingPage = lazy(() => import('@/pages/Tracking'));
const StatsPage = lazy(() => import('@/pages/Stats'));
const WrappedPage = lazy(() => import('@/pages/Wrapped'));
const SharedRecapPage = lazy(() => import('@/pages/SharedRecap'));
const ProfilePage = lazy(() => import('@/pages/Profile'));
const SettingsPage = lazy(() => import('@/pages/Settings'));
const NotificationsPage = lazy(() => import('@/pages/Notifications'));
const MessagesPage = lazy(() => import('@/pages/Messages'));
const ListsPage = lazy(() => import('@/pages/Lists'));
const ListDetailPage = lazy(() => import('@/pages/ListDetail'));
const AboutPage = lazy(() => import('@/pages/About'));
const WhatsNewPage = lazy(() => import('@/pages/WhatsNew'));
const LandingPage = lazy(() => import('@/pages/Landing'));
const PrivacyPage = lazy(() => import('@/pages/Privacy'));
const AccountDeletionPage = lazy(() => import('@/pages/AccountDeletion'));
const TermsPage = lazy(() => import('@/pages/Terms'));
const CommunityGuidelinesPage = lazy(() => import('@/pages/CommunityGuidelines'));
const ModerationPage = lazy(() => import('@/pages/Moderation'));
const NotFoundPage = lazy(() => import('@/pages/NotFound'));

function PageLoader() {
  return (
    <div className="flex min-h-[calc(100dvh-4rem)] items-center justify-center">
      <Loader2
        className="h-6 w-6 animate-spin text-[hsl(var(--primary))]"
        aria-label="Loading page"
      />
    </div>
  );
}

function ProtectedRoute({ children }: { children: React.ReactNode }) {
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated)();
  const location = useLocation();
  const returnTo = `${location.pathname}${location.search}${location.hash}`;
  if (!isAuthenticated) return <Navigate to={loginPathFor(returnTo)} replace />;
  return <>{children}</>;
}

/**
 * A title in the application for a member; for anyone else, its public page.
 *
 * A shared `/media/550` link used to send a signed-out reader to the sign-in
 * form, with nothing about the film they had been sent. The backend renders a
 * readable page for every catalogued title, so they go there instead — a full
 * navigation, since that page is not part of this application. Its call to
 * action leads back here through sign-in.
 */
function MediaRoute() {
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated)();
  const locale = useLocaleStore((s) => s.locale);
  const { id } = useParams();
  const location = useLocation();
  const publicPath = isAuthenticated
    ? null
    : publicTitlePath(locale, new URLSearchParams(location.search).get('type'), id);

  useEffect(() => {
    if (publicPath) window.location.replace(publicPath);
  }, [publicPath]);

  if (isAuthenticated) return <MediaDetail />;
  if (!publicPath) {
    const returnTo = `${location.pathname}${location.search}${location.hash}`;
    return <Navigate to={loginPathFor(returnTo)} replace />;
  }
  return <PageLoader />;
}

/** The dashboard for a member, an explanation for everyone else. */
function HomeRoute() {
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated)();
  return isAuthenticated ? <Dashboard /> : <LandingPage />;
}

function PublicOnlyRoute({ children }: { children: React.ReactNode }) {
  const isAuthenticated = useAuthStore((s) => s.isAuthenticated)();
  const location = useLocation();
  const returnTo = safeReturnTo(new URLSearchParams(location.search).get('returnTo'));
  if (isAuthenticated) return <Navigate to={returnTo} replace />;
  return <>{children}</>;
}

export default function App() {
  // Reset the boundary on navigation so a crashed page recovers once the user
  // moves elsewhere, instead of staying stuck on the fallback.
  const location = useLocation();
  const authStatus = useAuthStore((state) => state.status);
  const authenticated = authStatus === 'authenticated';

  useCanonicalUrl();
  // Loads this device's encryption keys once, so every screen branches on one
  // answer rather than working it out separately and disagreeing.
  useEncryptionSession();

  useEffect(() => {
    void bootstrapSession();
  }, []);

  if (authStatus === 'loading') {
    return (
      <div className="flex min-h-dvh items-center justify-center bg-[hsl(var(--background))]">
        <Loader2
          className="h-6 w-6 animate-spin text-[hsl(var(--primary))]"
          aria-label="Loading session"
        />
      </div>
    );
  }

  return (
    <div className="flex min-h-dvh flex-col bg-[hsl(var(--background))] text-[hsl(var(--foreground))]">
      <Navbar />
      {authenticated && <EmailVerificationBanner />}
      {authenticated && <TermsAcceptanceGate />}
      <main
        className={`flex-1 ${
          authenticated
            ? 'pb-[calc(4.5rem+env(safe-area-inset-bottom))] md:pb-0'
            : ''
        }`}
      >
        <ErrorBoundary key={location.pathname}>
          <Suspense fallback={<PageLoader />}>
            <Routes>
              <Route path="/login" element={<PublicOnlyRoute><LoginPage /></PublicOnlyRoute>} />
              <Route path="/register" element={<PublicOnlyRoute><RegisterPage /></PublicOnlyRoute>} />
              <Route path="/forgot-password" element={<PublicOnlyRoute><ForgotPasswordPage /></PublicOnlyRoute>} />
              <Route path="/reset-password" element={<PublicOnlyRoute><ResetPasswordPage /></PublicOnlyRoute>} />
              {/* Reachable whether or not a session is active — a user may open the link on any device. */}
              <Route path="/verify-email" element={<VerifyEmailPage />} />
              {/* Not PublicOnly: the link is opened from an inbox, which may or
                  may not be the browser holding the session. */}
              <Route path="/confirm-email-change" element={<ConfirmEmailChangePage />} />
              <Route path="/about" element={<AboutPage />} />
              <Route path="/whats-new" element={<WhatsNewPage />} />
              <Route path="/noutati" element={<Navigate to="/whats-new" replace />} />
              <Route path="/privacy" element={<PrivacyPage />} />
              <Route path="/account-deletion" element={<AccountDeletionPage />} />
              <Route path="/terms" element={<TermsPage />} />
              <Route path="/community-guidelines" element={<CommunityGuidelinesPage />} />
              {/* `/` is the address every canonical points at and the one a
                  shared link or a search result lands on. Sending a stranger
                  straight to a sign-in form greeted them with "welcome back"
                  and told them nothing about what they had arrived at. */}
              <Route path="/" element={<HomeRoute />} />
              <Route path="/search" element={<ProtectedRoute><SearchPage /></ProtectedRoute>} />
              <Route path="/calendar" element={<ProtectedRoute><CalendarPage /></ProtectedRoute>} />
              <Route path="/media/:id" element={<MediaRoute />} />
              <Route path="/episodes/:id" element={<ProtectedRoute><EpisodeDetailPage /></ProtectedRoute>} />
              <Route path="/tracking" element={<ProtectedRoute><TrackingPage /></ProtectedRoute>} />
              <Route path="/stats" element={<ProtectedRoute><StatsPage /></ProtectedRoute>} />
              <Route path="/wrapped" element={<ProtectedRoute><WrappedPage /></ProtectedRoute>} />
              {/* Open to anybody holding the link, account or not. */}
              <Route path="/recap/:id" element={<SharedRecapPage />} />
              <Route path="/profile/:username" element={<ProtectedRoute><ProfilePage /></ProtectedRoute>} />
              <Route path="/settings" element={<ProtectedRoute><SettingsPage /></ProtectedRoute>} />
              <Route path="/notifications" element={<ProtectedRoute><NotificationsPage /></ProtectedRoute>} />
              <Route path="/messages" element={<ProtectedRoute><MessagesPage /></ProtectedRoute>} />
              <Route path="/messages/:username" element={<ProtectedRoute><MessagesPage /></ProtectedRoute>} />
              <Route path="/lists" element={<ProtectedRoute><ListsPage /></ProtectedRoute>} />
              <Route path="/lists/:id" element={<ListDetailPage />} />
              <Route path="/moderation" element={<ProtectedRoute><ModerationPage /></ProtectedRoute>} />
              {/* Anything unmatched rendered nothing at all, so a mistyped
                  address showed a blank page under the navbar. */}
              <Route path="*" element={<NotFoundPage />} />
            </Routes>
          </Suspense>
        </ErrorBoundary>
      </main>
      {authenticated && <EventStream />}
      {authenticated && <MobileTabBar />}
    </div>
  );
}
