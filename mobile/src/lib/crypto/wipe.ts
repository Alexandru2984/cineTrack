/// Scrubbing an identity's key material, kept apart from `core.ts`.
///
/// The encryption store calls this on every sign-out. On the web the store is
/// part of the initial route, and importing this from `core.ts` pulled every
/// crypto primitive onto that route with it — from September to December 2026,
/// unnoticed until a crypto library update pushed the route over its budget;
/// `bench/frontend/check_bundle_budget.mjs` now fails if that happens again.
/// The native client keeps the same layout, so `core.ts` stays identical on
/// both (`scripts/tests/crypto_core_parity_test.sh`).
import type { IdentityKeyPair } from '@/lib/crypto/core';

/** Best-effort scrub of an identity's private key bytes before it is dropped.
 *
 *  JavaScript cannot guarantee zeroization — the runtime may already have copied
 *  a buffer during garbage collection — but overwriting the arrays still held
 *  removes the obvious plaintext copy from the heap rather than waiting for the
 *  collector. Only the private halves are sensitive; the public keys are not. */
export function wipeIdentity(identity: IdentityKeyPair): void {
  identity.exchangePrivateKey.fill(0);
  identity.signingPrivateKey.fill(0);
}
