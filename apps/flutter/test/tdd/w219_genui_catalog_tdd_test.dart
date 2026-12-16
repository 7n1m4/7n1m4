// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:genui/genui.dart';

import 'package:anima_control/features/chat/genui_catalog.dart';

/// Item names the no-asset basic catalog keeps (18 basic items minus the
/// asset-backed AudioPlayer/Image/Video removed by asNoAssetCatalog).
const _expectedItemNames = <String>{
  'Button',
  'Card',
  'CheckBox',
  'ChoicePicker',
  'Column',
  'DateTimeInput',
  'Divider',
  'Icon',
  'List',
  'Modal',
  'Row',
  'Slider',
  'Tabs',
  'Text',
  'TextField',
};

/// Client-function names kept after prod removes only openUrl from
/// BasicFunctions.all (14 basic functions minus openUrl).
const _expectedFunctionNames = <String>{
  'and',
  'email',
  'formatCurrency',
  'formatDate',
  'formatNumber',
  'formatString',
  'length',
  'not',
  'numeric',
  'or',
  'pluralize',
  'regex',
  'required',
};

Set<String> _itemNames(Catalog catalog) =>
    catalog.items.map((item) => item.name).toSet();

Set<String> _functionNames(Catalog catalog) =>
    catalog.functions.map((function) => function.name).toSet();

void main() {
  group('airiGenUiCatalog', () {
    test('excludes the openUrl client function removed in prod', () {
      final catalog = airiGenUiCatalog();

      expect(BasicFunctions.openUrlFunction.name, 'openUrl');
      expect(_functionNames(catalog), isNot(contains('openUrl')));
      expect(
        BasicFunctions.all.map((function) => function.name),
        contains('openUrl'),
      );
    });

    test('keeps exactly the non-openUrl basic functions', () {
      expect(_functionNames(airiGenUiCatalog()), _expectedFunctionNames);
    });

    test('excludes asset-backed items removed by the no-asset catalog', () {
      final names = _itemNames(airiGenUiCatalog());
      final assetNames = <String>{
        BasicCatalogItems.audioPlayer.name,
        BasicCatalogItems.image.name,
        BasicCatalogItems.video.name,
      };

      expect(assetNames, <String>{'AudioPlayer', 'Image', 'Video'});
      expect(names.intersection(assetNames), isEmpty);
      expect(names, isNot(containsAll(<String>{'AudioPlayer', 'Image', 'Video'})));
    });

    test('contains exactly the expected non-asset item names', () {
      final catalog = airiGenUiCatalog();
      final fullNames = BasicCatalogItems.asCatalog().items
          .map((item) => item.name)
          .toSet();
      final assetNames = <String>{
        BasicCatalogItems.audioPlayer.name,
        BasicCatalogItems.image.name,
        BasicCatalogItems.video.name,
      };

      expect(_itemNames(catalog), _expectedItemNames);
      expect(_itemNames(catalog), fullNames.difference(assetNames));
    });

    test('is non-empty with a stable item and function count', () {
      final catalog = airiGenUiCatalog();

      expect(catalog.items, isNotEmpty);
      expect(catalog.functions, isNotEmpty);
      expect(catalog.items.length, 15);
      expect(catalog.functions.length, 13);
      expect(_itemNames(catalog), hasLength(catalog.items.length));
      expect(_functionNames(catalog), hasLength(catalog.functions.length));
    });

    test('has no duplicate item or function names', () {
      final catalog = airiGenUiCatalog();
      final itemList = catalog.items.map((item) => item.name).toList();
      final functionList =
          catalog.functions.map((function) => function.name).toList();

      expect(itemList.toSet(), hasLength(itemList.length));
      expect(functionList.toSet(), hasLength(functionList.length));
    });

    test('repeated calls return equal item and function name sets', () {
      final first = airiGenUiCatalog();
      final second = airiGenUiCatalog();

      expect(_itemNames(second), _itemNames(first));
      expect(_functionNames(second), _functionNames(first));
      expect(second.catalogId, first.catalogId);
      expect(second.catalogIdAliases, first.catalogIdAliases);
      expect(second.systemPromptFragments, first.systemPromptFragments);
      expect(first.items.length, second.items.length);
      expect(first.functions.length, second.functions.length);
    });

    test('preserves the basic catalog id and its legacy alias', () {
      final catalog = airiGenUiCatalog();

      expect(
        catalog.catalogId,
        'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json',
      );
      expect(
        catalog.catalogIdAliases,
        contains(
          'https://a2ui.org/specification/v0_9/basic_catalog.json',
        ),
      );
      expect(
        catalog.matchesId(
          'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json',
        ),
        isTrue,
      );
      expect(
        catalog.matchesId(
          'https://a2ui.org/specification/v0_9/basic_catalog.json',
        ),
        isTrue,
      );
      expect(catalog.matchesId('https://example.invalid/not-airi.json'), isFalse);
    });

    test('carries the basic system prompt fragments', () {
      final catalog = airiGenUiCatalog();
      final baseline = BasicCatalogItems.asCatalog();

      expect(catalog.systemPromptFragments, baseline.systemPromptFragments);
      expect(catalog.systemPromptFragments, isNotEmpty);
      expect(catalog.systemPromptFragments.first, contains('REQUIRED PROPERTIES'));
    });

    test('differs from the full basic catalog only by the traced exclusions', () {
      final catalog = airiGenUiCatalog();
      final full = BasicCatalogItems.asCatalog();

      expect(
        full.items.map((item) => item.name).toSet().difference(
              _itemNames(catalog),
            ),
        <String>{'AudioPlayer', 'Image', 'Video'},
      );
      expect(
        full.functions.map((function) => function.name).toSet().difference(
              _functionNames(catalog),
            ),
        <String>{'openUrl'},
      );
      expect(_itemNames(catalog), isNotEmpty);
      expect(_functionNames(catalog), isNotEmpty);
    });

    test('advertises the same components and functions in capabilities JSON', () {
      final catalog = airiGenUiCatalog();
      final capabilities = catalog.toCapabilitiesJson();

      final components = capabilities['components'] as Map<dynamic, dynamic>;
      final functions = capabilities['functions'] as List<dynamic>;
      final advertisedFunctions = functions
          .map((function) => (function as Map<dynamic, dynamic>)['name'] as String)
          .toSet();

      expect(components.keys.toSet(), _expectedItemNames);
      expect(advertisedFunctions, _expectedFunctionNames);
      expect(advertisedFunctions, isNot(contains('openUrl')));
      expect(
        capabilities['catalogId'],
        'https://a2ui.org/specification/v0_9/catalogs/basic/catalog.json',
      );
    });

    test('every advertised component has a non-empty schema map', () {
      final catalog = airiGenUiCatalog();
      final components =
          catalog.toCapabilitiesJson()['components'] as Map<dynamic, dynamic>;

      expect(components, hasLength(_expectedItemNames.length));
      for (final entry in components.entries) {
        expect(entry.value, isA<Map<dynamic, dynamic>>());
        expect(
          (entry.value as Map<dynamic, dynamic>).isNotEmpty,
          isTrue,
          reason: '${entry.key} schema must not be empty',
        );
      }
    });
  });
}
