// SPDX-License-Identifier: MIT

import 'package:flutter_test/flutter_test.dart';
import 'package:genui/genui.dart';
import 'package:flutter/widgets.dart';

import 'package:anima_control/features/chat/genui_catalog.dart';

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

CatalogItemContext _itemContext({
  required BuildContext buildContext,
  required String type,
  Object? data,
}) {
  final dataModel = InMemoryDataModel();
  final dataContext = DataContext(dataModel, DataPath.root);
  return CatalogItemContext(
    data: data ?? <String, dynamic>{},
    id: 'root',
    type: type,
    buildChild: (String childId, [DataContext? childDataContext]) {
      throw UnimplementedError('buildChild not used in catalog edge-case tests');
    },
    dispatchEvent: (UiEvent event) {},
    buildContext: buildContext,
    dataContext: dataContext,
    getComponent: (String componentId) => null,
    getCatalogItem: (String type) => null,
    surfaceId: 'main',
    reportError: (Object error, StackTrace? stackTrace) {},
  );
}

void main() {
  group('airiGenUiCatalog edge cases', () {
    test('registers exactly the non-asset component types', () {
      final catalog = airiGenUiCatalog();

      expect(_itemNames(catalog), _expectedItemNames);
      expect(catalog.items.length, _expectedItemNames.length);
      expect(
        _itemNames(catalog),
        isNot(containsAll(<String>{'AudioPlayer', 'Image', 'Video'})),
      );
    });

    test('registers exactly the basic client functions minus openUrl', () {
      final catalog = airiGenUiCatalog();

      expect(_functionNames(catalog), _expectedFunctionNames);
      expect(_functionNames(catalog), isNot(contains('openUrl')));
      expect(catalog.functions.length, _expectedFunctionNames.length);
    });

    test('resolves its own catalog id and legacy alias, rejects unknown ids', () {
      final catalog = airiGenUiCatalog();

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

    testWidgets('buildWidget resolves a known component type by name', (
      tester,
    ) async {
      final catalog = airiGenUiCatalog();
      late BuildContext buildContext;
      await tester.pumpWidget(
        Builder(builder: (context) {
          buildContext = context;
          return const SizedBox.shrink();
        }),
      );

      final widget = catalog.buildWidget(
        _itemContext(
          buildContext: buildContext,
          type: 'Text',
          data: <String, dynamic>{'text': 'hello'},
        ),
      );

      expect(widget, isNotNull);
    });

    testWidgets(
      'buildWidget throws CatalogItemNotFoundException for an unknown type',
      (tester) async {
        final catalog = airiGenUiCatalog();
        late BuildContext buildContext;
        await tester.pumpWidget(
          Builder(builder: (context) {
            buildContext = context;
            return const SizedBox.shrink();
          }),
        );

        expect(
          () => catalog.buildWidget(
            _itemContext(
              buildContext: buildContext,
              type: 'DoesNotExist',
            ),
          ),
          throwsA(isA<CatalogItemNotFoundException>()),
        );
      },
    );
  });
}
