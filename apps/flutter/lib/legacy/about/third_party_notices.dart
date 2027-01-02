// SPDX-License-Identifier: MIT

// Static licensing policy for the mobile client. No telemetry, no update
// checks, no daemon state: the facts below are properties of the shipped
// artifact, so they live in the client rather than in daemon-owned settings.
//
// The shipped notice set is the bundled copy under `apps/flutter/assets/
// notices/`: `THIRD_PARTY_NOTICES.md` plus the verbatim texts in `LICENSES/`,
// declared as assets of this client (`apps/flutter/pubspec.yaml`). An AAB or
// IPA built by `.github/workflows/release-flutter-mobile.yml` carries them
// inside the app bundle, so [thirdPartyNoticesAssetPath] /
// [licenseTextAssetPath] resolve on device with no network and no repository
// checkout. There is no repository-root copy: the root `THIRD_PARTY_NOTICES.md`
// and `LICENSES/` were deleted with the Live2D/Cubism, Spine and MMD toolkit
// purge and must not be recreated.

/// Bundled path of the distribution notice set.
const String thirdPartyNoticesAssetPath =
    'assets/notices/THIRD_PARTY_NOTICES.md';

/// Bundled directory of verbatim license texts.
const String licenseTextsAssetDirectory = 'assets/notices/LICENSES';

/// Verbatim text of one entry of `LICENSES/`, e.g. `MIT.txt`.
String licenseTextAssetPath(String fileName) =>
    '$licenseTextsAssetDirectory/$fileName';

/// The license for Anima's own source code.
const String projectLicenseSummary = 'MIT';

/// One bundled license text, as shown in the in-app notice list.
class BundledLicenseNotice {
  const BundledLicenseNotice({required this.fileName, required this.covers});

  /// File name inside [licenseTextsAssetDirectory].
  final String fileName;

  /// What the text applies to, in the client's own words.
  final String covers;

  String get assetPath => licenseTextAssetPath(fileName);
}

/// The texts a recipient of an AAB/IPA may need, in reading order.
const List<BundledLicenseNotice> bundledLicenseNotices = <BundledLicenseNotice>[
  BundledLicenseNotice(
    fileName: 'MIT.txt',
    covers: 'Anima (Rust workspace, Flutter client and native rendering plugin).',
  ),
  BundledLicenseNotice(
    fileName: 'BSD-3-Clause.txt',
    covers: 'Flutter SDK packages (Copyright 2013 The Flutter Authors).',
  ),
  BundledLicenseNotice(
    fileName: 'Apache-2.0.txt',
    covers: 'Apache-2.0 components, including a2ui_core.',
  ),
  BundledLicenseNotice(
    fileName: 'MPL-2.0.txt',
    covers: 'The dbus package for Flutter.',
  ),
  BundledLicenseNotice(
    fileName: 'ISC.txt',
    covers: 'The `yaml` package (Eemeli Aro).',
  ),
  BundledLicenseNotice(
    fileName: 'OFL-1.1.txt',
    covers: 'Bundled fonts; per-font copyright is recorded in the notice set.',
  ),
  BundledLicenseNotice(
    fileName: 'Spine-Runtimes-License-Agreement-2025-04-05.txt',
    covers:
        'Spine Runtimes 4.2 line (Copyright 2013-2025, Esoteric Software LLC).',
  ),
  BundledLicenseNotice(
    fileName: 'Spine-Runtimes-License-Agreement-2019-05-01.txt',
    covers: 'Spine Runtimes 4.0/4.1 lines (Copyright 2013-2019, Esoteric Software LLC).',
  ),
  BundledLicenseNotice(
    fileName: 'GPL-3.0-or-later.txt',
    covers: 'Alternative to MIT for JSZip in the former web client.',
  ),
];

/// Facts the notice set records that a user of a build must be told.
const List<String> distributionNoticeFacts = <String>[
  'The bundled notice copies still include the historical Spine Runtimes '
      'License Agreements; the Spine Runtimes are retired from the active Open '
      'Avatar Stage, so no current build embeds them and no Spine Editor '
      'license applies.',
  'No character model is bundled. VRM, Inochi2D and Tachie portraits are '
      'user-supplied, and the user is responsible for the license of every '
      'asset they load.',
  'Live2D/Cubism, Spine and MMD are retired and purged from this app: no '
      'Live2D/Cubism notices or binaries are shipped, there is no model-kind '
      'gate, and no legal review is pending.',
];
