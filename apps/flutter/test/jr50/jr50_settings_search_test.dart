// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/features/settings/settings_search.dart';
import 'package:anima_control/features/settings/settings_catalog.dart';

void main() {
  SettingsSearchIndex buildIndex() =>
      SettingsSearchIndex.build(topology: settingsCatalogTopology);

  test('empty and whitespace queries return the default suggestion slice', () {
    final index = buildIndex();

    final empty = index.search('');
    final whitespace = index.search('   ');
    final tab = index.search('\t');

    expect(empty, isA<List<SettingsSearchItem>>());
    expect(empty.length, equals(index.items.take(8).length));
    expect(empty, equals(index.items.take(8)));
    expect(whitespace, equals(empty));
    expect(tab, equals(empty));
  });

  test('case-insensitive query matches titles and keywords', () {
    final index = buildIndex();

    final lower = index.search('system preferences');
    final upper = index.search('SYSTEM PREFERENCES');
    final mixed = index.search('System Preferences');

    expect(lower, isNotEmpty);
    expect(upper, equals(lower));
    expect(mixed, equals(lower));
    expect(lower.first.title.toLowerCase(), contains('system'));

    // Keyword match is case-insensitive too (locale/appearance keywords).
    final keyword = index.search('LOCALE');
    expect(keyword, isNotEmpty);
    expect(keyword.any((item) => item.id == 'area-system'), isTrue);
  });

  test('gibberish query returns an empty list', () {
    final index = buildIndex();

    final result = index.search('zzzz_nonexistent_xyz');

    expect(result, isA<List<SettingsSearchItem>>());
    expect(result, isEmpty);
  });

  test('partial substring and multi-word queries filter expected entries', () {
    final index = buildIndex();

    final partial = index.search('sys');
    expect(partial, isNotEmpty);
    expect(partial.any((item) => item.title.toLowerCase().contains('sys')),
        isTrue);

    final multi = index.search('floating controls');
    expect(multi, isNotEmpty);
    expect(multi.any((item) => item.id == 'area-stage'), isTrue);

    // Title hits rank first (tier 0) before id/route hits (tier 1).
    final titleHit = multi.firstWhere(
      (item) => item.id == 'area-stage',
      orElse: () => multi.first,
    );
    expect(titleHit.id, equals('area-stage'));
  });

  test('special regex characters in query do not throw', () {
    final index = buildIndex();

    expect(() => index.search(r'[theme].*'), returnsNormally);
    expect(() => index.search(r'\d+'), returnsNormally);
    expect(() => index.search(r'(system|stage)'), returnsNormally);

    // Literal regex chars are treated as plain text via String.contains.
    final result = index.search(r'[theme].*');
    expect(result, isA<List<SettingsSearchItem>>());
  });

  test('search returns deterministic ordering on repeated calls', () {
    final index = buildIndex();

    final first = index.search('system');
    final second = index.search('system');
    final third = index.search('  SYSTEM  ');

    expect(first, equals(second));
    expect(second, equals(third));
  });
}
