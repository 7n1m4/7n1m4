// SPDX-License-Identifier: MIT
import 'package:anima_control/legacy/about/third_party_notices.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('licenseTextAssetPath', () {
    test('joins a normal filename to the licenses directory', () {
      expect(
        licenseTextAssetPath('MIT.txt'),
        'assets/notices/LICENSES/MIT.txt',
      );
      expect(
        licenseTextAssetPath('Apache-2.0.txt'),
        'assets/notices/LICENSES/Apache-2.0.txt',
      );
    });

    test('empty filename yields directory with trailing slash verbatim', () {
      expect(licenseTextAssetPath(''), 'assets/notices/LICENSES/');
    });

    test(
      'traversal-ish / nested / non-txt inputs are passed through verbatim',
      () {
        // Prod logic is plain interpolation: no sanitisation is applied.
        expect(
          licenseTextAssetPath('../THIRD_PARTY_NOTICES.md'),
          'assets/notices/LICENSES/../THIRD_PARTY_NOTICES.md',
        );
        expect(
          licenseTextAssetPath('sub/dir/LICENSE'),
          'assets/notices/LICENSES/sub/dir/LICENSE',
        );
        expect(
          licenseTextAssetPath('/etc/passwd'),
          'assets/notices/LICENSES//etc/passwd',
        );
        expect(licenseTextAssetPath('MIT'), 'assets/notices/LICENSES/MIT');
        expect(
          licenseTextAssetPath('MIT.txt '),
          'assets/notices/LICENSES/MIT.txt ',
        );
        expect(
          licenseTextAssetPath(' mit.txt'),
          'assets/notices/LICENSES/ mit.txt',
        );
      },
    );
  });

  group('constants', () {
    test('bundled paths and project license are exact shipped values', () {
      expect(
        thirdPartyNoticesAssetPath,
        'assets/notices/THIRD_PARTY_NOTICES.md',
      );
      expect(licenseTextsAssetDirectory, 'assets/notices/LICENSES');
      expect(projectLicenseSummary, 'MIT');
      expect(
        licenseTextAssetPath('x').startsWith('$licenseTextsAssetDirectory/'),
        isTrue,
      );
    });
  });

  group('BundledLicenseNotice', () {
    test('fields stored and assetPath delegates to licenseTextAssetPath', () {
      const notice = BundledLicenseNotice(
        fileName: 'MIT.txt',
        covers: 'Anima itself.',
      );
      expect(notice.fileName, 'MIT.txt');
      expect(notice.covers, 'Anima itself.');
      expect(notice.assetPath, 'assets/notices/LICENSES/MIT.txt');
      expect(notice.assetPath, licenseTextAssetPath(notice.fileName));
    });

    test('no value equality: identical fields are not equal instances', () {
      const a = BundledLicenseNotice(
        fileName: 'MIT.txt',
        covers: 'Anima itself.',
      );
      // ignore: prefer_const_constructors
      final b = BundledLicenseNotice(
        fileName: 'MIT.txt',
        covers: 'Anima itself.',
      );
      // Const canonicalisation makes a runtime-equal only to another const.
      expect(a, same(a));
      expect(a == b, isFalse);
      expect(identical(a, b), isFalse);
    });

    test('assetPath reflects empty and nested fileName verbatim', () {
      const empty = BundledLicenseNotice(fileName: '', covers: 'none');
      expect(empty.assetPath, 'assets/notices/LICENSES/');
      const nested = BundledLicenseNotice(fileName: '../x.txt', covers: 'none');
      expect(nested.assetPath, 'assets/notices/LICENSES/../x.txt');
    });
  });

  group('bundledLicenseNotices list', () {
    test('has exactly 9 entries in the documented reading order', () {
      expect(bundledLicenseNotices.length, 9);
      expect(bundledLicenseNotices.map((n) => n.fileName).toList(), [
        'MIT.txt',
        'BSD-3-Clause.txt',
        'Apache-2.0.txt',
        'MPL-2.0.txt',
        'ISC.txt',
        'OFL-1.1.txt',
        'Spine-Runtimes-License-Agreement-2025-04-05.txt',
        'Spine-Runtimes-License-Agreement-2019-05-01.txt',
        'GPL-3.0-or-later.txt',
      ]);
    });

    test(
      'every notice covers is non-empty and assetPath matches its fileName',
      () {
        for (final n in bundledLicenseNotices) {
          expect(n.covers.trim(), isNotEmpty, reason: n.fileName);
          expect(n.fileName.endsWith('.txt'), isTrue, reason: n.fileName);
          expect(n.fileName.contains('/'), isFalse, reason: n.fileName);
          expect(n.assetPath, 'assets/notices/LICENSES/${n.fileName}');
        }
        // File names are unique.
        expect(bundledLicenseNotices.map((n) => n.fileName).toSet().length, 9);
      },
    );

    test('key cover texts mention the components they claim', () {
      final byFile = {
        for (final n in bundledLicenseNotices) n.fileName: n.covers,
      };
      expect(byFile['MIT.txt'], contains('Anima'));
      expect(byFile['BSD-3-Clause.txt'], contains('Flutter'));
      expect(byFile['Apache-2.0.txt'], contains('Apache-2.0'));
      expect(byFile['MPL-2.0.txt'], contains('dbus'));
      expect(byFile['ISC.txt'], contains('yaml'));
      expect(byFile['OFL-1.1.txt'], contains('font'));
      expect(
        byFile['Spine-Runtimes-License-Agreement-2025-04-05.txt'],
        contains('4.2'),
      );
      expect(
        byFile['Spine-Runtimes-License-Agreement-2019-05-01.txt'],
        contains('4.0/4.1'),
      );
      expect(byFile['GPL-3.0-or-later.txt'], contains('JSZip'));
    });

    test('two Spine entries are adjacent and ordered newest-first', () {
      final names = bundledLicenseNotices.map((n) => n.fileName).toList();
      final i2025 = names.indexOf(
        'Spine-Runtimes-License-Agreement-2025-04-05.txt',
      );
      final i2019 = names.indexOf(
        'Spine-Runtimes-License-Agreement-2019-05-01.txt',
      );
      expect(i2025, 6);
      expect(i2019, i2025 + 1);
    });
  });

  group('distributionNoticeFacts', () {
    test('has exactly 3 facts covering retired toolkits, user models and '
        'the retired Live2D/Cubism kind', () {
      expect(distributionNoticeFacts.length, 3);
      expect(distributionNoticeFacts[0], contains('Spine Runtimes'));
      expect(distributionNoticeFacts[0], contains('retired'));
      expect(distributionNoticeFacts[0], contains('no Spine Editor'));
      expect(
        distributionNoticeFacts[1],
        contains('No character model is bundled'),
      );
      expect(distributionNoticeFacts[1], contains('user-supplied'));
      expect(distributionNoticeFacts[1], contains('Inochi2D'));
      expect(distributionNoticeFacts[2], contains('Live2D/Cubism'));
      expect(distributionNoticeFacts[2], contains('retired and purged'));
      expect(distributionNoticeFacts[2], contains('no model-kind gate'));
      expect(
        distributionNoticeFacts[2],
        contains('no legal review is pending'),
      );
      for (final f in distributionNoticeFacts) {
        expect(f.trim().endsWith('.'), isTrue);
      }
    });
  });
}
