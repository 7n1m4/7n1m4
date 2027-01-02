# Bundled distribution notices for Anima (MIT)

`THIRD_PARTY_NOTICES.md` and `LICENSES/*.txt` in this directory are the
Flutter asset copies declared in `apps/flutter/pubspec.yaml` so a release build
carries the MIT notice set inside the app bundle. They are not a live notice
contract: the Live2D/Cubism, Spine and MMD toolkits and their legal gates are
retired from this app, with no pending legal review. The repository-root
`THIRD_PARTY_NOTICES.md` and root `LICENSES/` were deliberately deleted with
that toolkit purge and **must not be recreated or copied back**; the old `sed`
rebase recipe for `docs/design-live2d-legal-gate.md` and
`third-party/spine-runtimes/VERSIONS.md` is gone with both deleted paths.

The bundled copies still carry the older flat notice set, including dated Spine
agreements; those entries are historical asset bytes, not an active license
obligation, and no gate or legal review applies to Live2D/Cubism, Spine or MMD.
Rune embeds its own license records (`MIT` and the Inochi2D BSD-2-Clause notice
as `INOCHI2D_NOTICE` in `apps/anima/src/settings.rs`) and does not load this
bundle. Do not recreate the root notices/`LICENSES/` to make this directory
match: the purge is intentional.
