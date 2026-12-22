const { readFileSync } = jest.requireActual('fs') as {
  readFileSync: (path: string, encoding: 'utf8') => string;
};

const { pinBouncyCastle } = jest.requireActual('../../../plugins/with-pinned-bouncycastle') as {
  pinBouncyCastle: (contents: string) => string;
};

it('adds the pin to the Android build once', () => {
  const once = pinBouncyCastle('// build.gradle\n');

  expect(once).toMatch(/^\/\/ build\.gradle\n/);
  expect(once).toContain("details.requested.version == '[1.81,1.82)'");
  expect(once).toContain("details.useVersion('1.81')");
  expect(pinBouncyCastle(once)).toBe(once);
});

it('is one of the plugins the app is built with', () => {
  const app = jest.requireActual('../../../app.json') as { expo: { plugins: unknown[] } };

  expect(app.expo.plugins).toContain('./plugins/with-pinned-bouncycastle');
});

// A failure here means expo-updates moved to another bcutil. Check whether its
// POM still asks for bcprov by a range: if not, remove the plugin.
it('pins for the bcutil that expo-updates asks for', () => {
  const gradle = readFileSync('node_modules/expo-updates/android/build.gradle', 'utf8');

  expect(gradle).toContain('org.bouncycastle:bcutil-jdk15to18:1.81"');
});
