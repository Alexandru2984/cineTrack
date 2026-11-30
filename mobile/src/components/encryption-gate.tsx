import { KeyRound, ShieldCheck } from 'lucide-react-native';
import { useState } from 'react';
import { Pressable, StyleSheet, TextInput, View } from 'react-native';

import { AppButton } from '@/components/app-button';
import { AppText } from '@/components/app-text';
import { radius, spacing } from '@/constants/theme';
import {
  usePasswordCopyState,
  useRestoreEncryption,
  useSetupEncryption,
} from '@/hooks/use-encryption';
import { useSensitiveScreen } from '@/hooks/use-sensitive-screen';
import { useT } from '@/hooks/use-t';
import { useTheme } from '@/hooks/use-theme';
import {
  KeyMismatchError,
  PasswordRestoreUnavailableError,
  WrongSecretError,
} from '@/lib/crypto/session';
import { useEncryptionStore } from '@/store/encryption';

function Panel({ children }: { children: React.ReactNode }) {
  const theme = useTheme();
  return (
    <View style={[styles.panel, { backgroundColor: theme.surface, borderColor: theme.border }]}>
      {children}
    </View>
  );
}

/** The recovery code, shown exactly once.
 *
 *  Nobody else has a copy — that is the point, and it is also why this stays on
 *  screen until the user says they have it rather than passing by in a toast. */
export function RecoveryCode({
  code,
  onDone,
  title,
  body,
}: {
  code: string;
  onDone: () => void;
  title?: string;
  body?: string;
}) {
  const t = useT();
  const theme = useTheme();
  // The one secret that opens every message this account will ever receive,
  // on screen at the exact moment people switch apps to save it. Guarded like
  // the two-factor recovery codes in settings: no screenshots, and hidden from
  // the app-switcher snapshot whenever the app leaves the foreground.
  const concealed = useSensitiveScreen(true);

  return (
    <Panel>
      <View style={styles.heading}>
        <KeyRound color={theme.text} size={16} />
        <AppText variant="section">{title ?? t('encryption.recoveryTitle')}</AppText>
      </View>
      <AppText variant="caption" style={{ color: theme.mutedText }}>
        {body ?? t('encryption.recoveryBody')}
      </AppText>
      {concealed ? (
        <AppText muted style={[styles.code, { backgroundColor: theme.background }]}>
          {t('settings.hiddenBackground')}
        </AppText>
      ) : (
        <AppText selectable style={[styles.code, { backgroundColor: theme.background }]}>
          {code}
        </AppText>
      )}
      {/* Selectable rather than copyable: a clipboard dependency for one
          button is not worth carrying, and a recovery code that sits in the
          clipboard is not obviously an improvement anyway. */}
      <AppButton label={t('encryption.recoveryConfirm')} onPress={onDone} />
    </Panel>
  );
}

/** Turning encryption on.
 *
 *  It used to ask for the account password, to seal a second copy of the key
 *  with it. Nothing is derived from the password any more, so there is nothing
 *  to ask for: the button generates the identity and the recovery code that
 *  opens it. */
function SetupForm() {
  const t = useT();
  const theme = useTheme();
  const [recoveryCode, setRecoveryCode] = useState<string | null>(null);
  const setup = useSetupEncryption();

  if (recoveryCode) {
    return <RecoveryCode code={recoveryCode} onDone={() => setRecoveryCode(null)} />;
  }

  return (
    <Panel>
      <View style={styles.heading}>
        <ShieldCheck color={theme.text} size={16} />
        <AppText variant="section">{t('encryption.setupTitle')}</AppText>
      </View>
      <AppText variant="caption" style={{ color: theme.mutedText }}>
        {t('encryption.setupBody')}
      </AppText>
      <AppText variant="caption" style={{ color: theme.mutedText }}>
        {t('encryption.setupHint')}
      </AppText>
      {setup.isError ? (
        <AppText variant="caption" style={{ color: theme.danger }}>
          {t('encryption.failed')}
        </AppText>
      ) : null}
      <AppButton
        label={setup.isPending ? t('encryption.working') : t('encryption.setupAction')}
        disabled={setup.isPending}
        onPress={() =>
          setup.mutate(undefined, {
            onSuccess: (result) => setRecoveryCode(result.recoveryCode),
          })
        }
      />
    </Panel>
  );
}

function RestoreForm() {
  const t = useT();
  const theme = useTheme();
  // The password is offered only to accounts that still have a copy it opens —
  // everyone set up since the copy was removed, and everyone who has completed
  // the upgrade, has the recovery code and nothing else. Offering a choice that
  // cannot work would send people hunting for a password that was never going
  // to unlock anything.
  const { data: hasPasswordCopy = false } = usePasswordCopyState();
  const [kind, setKind] = useState<'password' | 'recovery'>('recovery');
  const [secret, setSecret] = useState('');
  const restore = useRestoreEncryption();

  const options = hasPasswordCopy ? (['password', 'recovery'] as const) : (['recovery'] as const);
  const active = hasPasswordCopy ? kind : 'recovery';
  // Typing the recovery code back in puts the same secret on screen; guard
  // the screen for as long as there is something in the field.
  useSensitiveScreen(secret.length > 0);

  const errorMessage = () => {
    if (restore.error instanceof WrongSecretError) return t('encryption.wrongSecret');
    if (restore.error instanceof KeyMismatchError) return t('encryption.keyMismatch');
    if (restore.error instanceof PasswordRestoreUnavailableError) {
      return t('encryption.passwordUnavailable');
    }
    return t('encryption.failed');
  };

  return (
    <Panel>
      <View style={styles.heading}>
        <KeyRound color={theme.text} size={16} />
        <AppText variant="section">{t('encryption.restoreTitle')}</AppText>
      </View>
      <AppText variant="caption" style={{ color: theme.mutedText }}>
        {t('encryption.restoreBody')}
      </AppText>
      <View style={styles.actions}>
        {options.map((option) => (
          <Pressable
            key={option}
            accessibilityRole="button"
            accessibilityState={{ selected: active === option }}
            onPress={() => {
              setKind(option);
              setSecret('');
              restore.reset();
            }}
            style={({ pressed }) => [
              styles.choice,
              {
                borderColor: active === option ? theme.primary : theme.border,
                opacity: pressed ? 0.6 : 1,
              },
            ]}
          >
            <AppText variant="caption">
              {option === 'password'
                ? t('encryption.restoreWithPassword')
                : t('encryption.restoreWithCode')}
            </AppText>
          </Pressable>
        ))}
      </View>
      <TextInput
        accessibilityLabel={
          active === 'password' ? t('encryption.password') : t('encryption.recoveryCode')
        }
        placeholder={
          active === 'password' ? t('encryption.password') : t('encryption.recoveryCode')
        }
        placeholderTextColor={theme.mutedText}
        secureTextEntry={active === 'password'}
        autoCapitalize="none"
        // Kept out of the keyboard's learned words and suggestions. A recovery
        // code is kept out of autofill too, which would otherwise store it; the
        // account password is left to the password manager that holds it.
        autoCorrect={false}
        spellCheck={false}
        autoComplete={active === 'password' ? 'current-password' : 'off'}
        importantForAutofill={active === 'password' ? 'auto' : 'no'}
        value={secret}
        onChangeText={setSecret}
        style={[styles.input, { borderColor: theme.border, color: theme.text }]}
      />
      {restore.isError ? (
        <AppText variant="caption" style={{ color: theme.danger }}>
          {errorMessage()}
        </AppText>
      ) : null}
      <AppButton
        label={restore.isPending ? t('encryption.working') : t('encryption.restoreAction')}
        disabled={!secret || restore.isPending}
        onPress={() =>
          restore.mutate({ secret, kind: active }, { onSuccess: () => setSecret('') })
        }
      />
    </Panel>
  );
}

/** Whatever the user has to do before this device can read messages — or
 *  nothing at all, which is the usual case. */
export function EncryptionGate() {
  const t = useT();
  const theme = useTheme();
  const status = useEncryptionStore((state) => state.status);

  if (status === 'ready' || status === 'loading') return null;
  if (status === 'unavailable') {
    return (
      <Panel>
        <AppText variant="caption" style={{ color: theme.mutedText }}>
          {t('encryption.unavailable')}
        </AppText>
      </Panel>
    );
  }
  return status === 'locked' ? <RestoreForm /> : <SetupForm />;
}

const styles = StyleSheet.create({
  panel: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: radius.lg,
    padding: spacing.md,
    gap: spacing.sm,
  },
  heading: { flexDirection: 'row', alignItems: 'center', gap: spacing.xs },
  code: {
    borderRadius: radius.md,
    paddingHorizontal: spacing.sm,
    paddingVertical: spacing.sm,
    fontFamily: 'monospace',
  },
  actions: { flexDirection: 'row', flexWrap: 'wrap', gap: spacing.sm, alignItems: 'center' },
  choice: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: radius.md,
    paddingHorizontal: spacing.sm,
    paddingVertical: spacing.xs,
  },
  input: {
    borderWidth: StyleSheet.hairlineWidth,
    borderRadius: radius.md,
    paddingHorizontal: spacing.sm,
    paddingVertical: spacing.sm,
  },
});
