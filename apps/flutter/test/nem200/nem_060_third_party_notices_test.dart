// SPDX-License-Identifier: MIT

// Deterministic unit tests for edge cases of third_party_notices.dart. No
// parser is exposed by this module, so "input handling" is exercised through
// licenseTextAssetPath and BundledLicenseNotice; no real assets, file system,
// or network is touched.

import 'package:anima_control/features/about/third_party_notices.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('licenseTextAssetPath edge cases', () {
    test('Unicode and shell-special filenames are passed through verbatim', () {
      // No sanitisation is applied: the interpolation is the entire contract.
      expect(
        licenseTextAssetPath('ライセンス.txt'),
        'assets/notices/LICENSES/ライセンス.txt',
      );
      expect(
        licenseTextAssetPath('MIT License.txt'),
        'assets/notices/LICENSES/MIT License.txt',
      );
      expect(
        licenseTextAssetPath('a;b&c.txt'),
        'assets/notices/LICENSES/a;b&c.txt',
      );
      expect(
        licenseTextAssetPath('MIT.txt '),
        'assets/notices/LICENSES/MIT.txt ',
      );
    });

    test('empty and whitespace-only filenames are passed through verbatim', () {
      expect(licenseTextAssetPath(''), 'assets/notices/LICENSES/');
      expect(licenseTextAssetPath('   '), 'assets/notices/LICENSES/   ');
      expect(licenseTextAssetPath('\t\n'), 'assets/notices/LICENSES/\t\n');
    });
  });

  group('bundledLicenseNotices loading integrity', () {
    test('every notice is a well-formed, loadable entry with non-empty attribution',
        () {
      for (final n in bundledLicenseNotices) {
        // fileName must be a plain, non-empty basename ending in .txt.
        expect(n.fileName, isNotEmpty, reason: n.fileName);
        expect(n.fileName.endsWith('.txt'), isTrue, reason: n.fileName);
        expect(n.fileName.contains('/'), isFalse, reason: n.fileName);
        expect(n.fileName.contains('..'), isFalse, reason: n.fileName);
        // covers (the attribution) must be non-empty.
        expect(n.covers.trim(), isNotEmpty, reason: n.fileName);
        // assetPath must reconstruct exactly from fileName.
        expect(n.assetPath, licenseTextAssetPath(n.fileName));
        expect(
          n.assetPath,
          'assets/notices/LICENSES/${n.fileName}',
        );
      }
    });

    test('all asset paths are unique (no loading collisions)', () {
      final paths = bundledLicenseNotices.map((n) => n.assetPath).toList();
      expect(paths.toSet().length, paths.length);
    });
  });

  group('distributionNoticeFacts integrity', () {
    test('exactly three non-empty facts, each ending with a period and pairwise distinct', () {
      expect(distributionNoticeFacts.length, 3);
      for (final f in distributionNoticeFacts) {
        expect(f.trim(), isNotEmpty);
        expect(f.trim().endsWith('.'), isTrue);
      }
      final set = distributionNoticeFacts.toSet();
      expect(set.length, distributionNoticeFacts.length);
    });
  });
}
