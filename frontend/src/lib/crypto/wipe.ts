/// Scrubbing an identity's key material, kept apart from `core.ts`.
///
/// The encryption store calls this on every sign-out, and the store is part of
/// the initial route. Imported from `core.ts`, it pulled every crypto primitive
/// onto that route with it — from September to December 2026, unnoticed until
/// a crypto library update pushed the route over its budget. `session.ts` and
/// `derive.ts` already go out of their way to keep that code off the route;
/// this keeps the store from undoing it. `check_bundle_budget.mjs` fails if the
/// primitives reach the initial route again.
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
