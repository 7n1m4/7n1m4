# Bundled distribution notices for Anima (MIT)

`THIRD_PARTY_NOTICES.md` and `LICENSES/*.txt` are copies of the
repository-root notice set (`/THIRD_PARTY_NOTICES.md`, `/LICENSES/`) — identical
except for the rebased links in `THIRD_PARTY_NOTICES.md` noted below. They are
declared as Flutter assets in `apps/flutter/pubspec.yaml` so a release AAB or
IPA built by `.github/workflows/release-flutter-mobile.yml` carries the notices
inside the app bundle. The retained Flutter About tab in
`apps/flutter/lib/legacy/about/about_screen.dart` displays the notice path and
reads individual license texts through `rootBundle`. Rune embeds the root texts
independently and does not load this bundle.

Do not edit a copy here. Change the repository-root files and re-copy, or the
in-app text and the repository text will disagree. Exception: after copying
`THIRD_PARTY_NOTICES.md` from the root, rebase its repo-root links to this
directory (four levels below the root) so they resolve from here:

```sh
sed -i 's|(docs/design-live2d-legal-gate.md)|(../../../../docs/design-live2d-legal-gate.md)|g; s|(third-party/spine-runtimes/VERSIONS.md)|(../../../../third-party/spine-runtimes/VERSIONS.md)|g' apps/flutter/assets/notices/THIRD_PARTY_NOTICES.md
```

Live2D / Cubism notices are deliberately absent; see §7 of the notice set and
`docs/design-live2d-legal-gate.md`.