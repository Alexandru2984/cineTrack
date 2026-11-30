import { act, render, screen } from '@testing-library/react-native';
import * as ScreenCapture from 'expo-screen-capture';
import { AppState, type AppStateStatus } from 'react-native';

import { RecoveryCode } from '@/components/encryption-gate';

jest.mock('expo-screen-capture', () => ({
  preventScreenCaptureAsync: jest.fn(() => Promise.resolve()),
  allowScreenCaptureAsync: jest.fn(() => Promise.resolve()),
}));
jest.mock('lucide-react-native', () => ({ KeyRound: () => null, ShieldCheck: () => null }));
jest.mock('@/hooks/use-t', () => ({ useT: () => (key: string) => key }));
// The gate's other forms reach for the network and the keychain; this test is
// about the one panel that shows the code.
jest.mock('@/hooks/use-encryption', () => ({
  usePasswordCopyState: jest.fn(),
  useRestoreEncryption: jest.fn(),
  useSetupEncryption: jest.fn(),
}));
jest.mock('@/store/encryption', () => ({ useEncryptionStore: jest.fn() }));
jest.mock('@/lib/crypto/session', () => ({
  KeyMismatchError: class extends Error {},
  PasswordRestoreUnavailableError: class extends Error {},
  WrongSecretError: class extends Error {},
}));

const CODE = 'ABCD-EFGH-IJKL-MNOP-QRST-UVWX-YZ23-4567';

describe('the encryption recovery code', () => {
  let changeAppState: ((state: AppStateStatus) => void) | undefined;

  beforeEach(() => {
    jest.clearAllMocks();
    changeAppState = undefined;
    // On a device the panel is drawn while the app is in front.
    Object.defineProperty(AppState, 'currentState', { value: 'active', configurable: true });
    jest.spyOn(AppState, 'addEventListener').mockImplementation((_type, listener) => {
      changeAppState = listener as (state: AppStateStatus) => void;
      return { remove: jest.fn() } as never;
    });
  });

  it('blocks screenshots while it is on screen, and lifts the block after', async () => {
    const view = await render(<RecoveryCode code={CODE} onDone={jest.fn()} />);
    expect(ScreenCapture.preventScreenCaptureAsync).toHaveBeenCalled();
    expect(screen.getByText(CODE)).toBeTruthy();

    await view.unmount();
    expect(ScreenCapture.allowScreenCaptureAsync).toHaveBeenCalled();
  });

  it('hides the code the moment the app leaves the foreground', async () => {
    // That is when the app-switcher snapshot is taken — and when people leave
    // to paste the code into a password manager.
    await render(<RecoveryCode code={CODE} onDone={jest.fn()} />);
    expect(changeAppState).toBeDefined();

    await act(async () => changeAppState?.('inactive'));
    expect(screen.queryByText(CODE)).toBeNull();
    expect(screen.getByText('settings.hiddenBackground')).toBeTruthy();

    await act(async () => changeAppState?.('active'));
    expect(screen.getByText(CODE)).toBeTruthy();
  });
});
