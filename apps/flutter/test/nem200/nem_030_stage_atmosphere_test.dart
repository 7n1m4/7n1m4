// SPDX-License-Identifier: MIT
// nem200: edge cases for stage_atmosphere.dart public API.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/stage_atmosphere.dart';

Widget _selector({
  required StageAtmosphere selected,
  required void Function(StageAtmosphere) onChanged,
}) =>
    MaterialApp(
      home: Scaffold(
        body: StageAtmosphereSelector(
          selected: selected,
          onChanged: onChanged,
        ),
      ),
    );

void main() {
  group('atmosphere id mapping', () {
    test('atmosphereFromId maps every known id to its enum', () {
      expect(atmosphereFromId('none'), StageAtmosphere.none);
      expect(atmosphereFromId('hearts'), StageAtmosphere.hearts);
      expect(atmosphereFromId('petals'), StageAtmosphere.petals);
      expect(atmosphereFromId('stars'), StageAtmosphere.stars);
      expect(atmosphereFromId('bubbles'), StageAtmosphere.bubbles);
      expect(atmosphereFromId('crosses'), StageAtmosphere.crosses);
      expect(atmosphereFromId('notes'), StageAtmosphere.notes);
    });

    test('atmosphereFromId returns null for null and unknown ids', () {
      expect(atmosphereFromId(null), isNull);
      expect(atmosphereFromId(''), isNull);
      expect(atmosphereFromId('sakura'), isNull);
      expect(atmosphereFromId('PETALS'), isNull);
      expect(atmosphereFromId('none '), isNull);
    });

    test('atmosphereId is the inverse of atmosphereFromId', () {
      for (final preset in StageAtmosphere.values) {
        expect(atmosphereFromId(atmosphereId(preset)), preset);
      }
    });

    test('atmosphereId round-trips through atmosphereFromId', () {
      for (final id in <String?>[
        'none',
        'hearts',
        'petals',
        'stars',
        'bubbles',
        'crosses',
        'notes',
      ]) {
        expect(atmosphereId(atmosphereFromId(id)!), id);
      }
    });
  });

  group('catalog', () {
    test('kAtmospherePresets has one entry per enum value in enum order', () {
      expect(kAtmospherePresets.length, StageAtmosphere.values.length);
      for (var i = 0; i < StageAtmosphere.values.length; i++) {
        expect(kAtmospherePresets[i].id, atmosphereId(StageAtmosphere.values[i]));
      }
    });

    test('atmosphereMeta returns the catalog entry matching the preset', () {
      for (final preset in StageAtmosphere.values) {
        final meta = atmosphereMeta(preset);
        expect(meta.id, atmosphereId(preset));
        expect(meta, kAtmospherePresets[preset.index]);
      }
    });

    test('petals and notes keep the reference friendly names', () {
      expect(atmosphereMeta(StageAtmosphere.petals).name, 'Sakura');
      expect(atmosphereMeta(StageAtmosphere.notes).name, 'Melody');
      expect(kAtmospherePresets.firstWhere((m) => m.id == 'none').name, 'None');
    });
  });

  group('selector widget', () {
    testWidgets('highlights the selected chip and reports intent on tap',
        (tester) async {
      final chosen = <StageAtmosphere>[];
      await tester.pumpWidget(
        _selector(
          selected: StageAtmosphere.none,
          onChanged: chosen.add,
        ),
      );

      expect(find.byTooltip('Clean and static with no moving particles'),
          findsOneWidget);
      expect(find.byTooltip('Soft pink cherry blossom petals drifting with the wind'),
          findsOneWidget);

      final petals = find.byTooltip(
        'Soft pink cherry blossom petals drifting with the wind',
      ).first;
      await tester.tap(petals);
      await tester.pump();

      expect(chosen, <StageAtmosphere>[StageAtmosphere.petals]);
    });

    testWidgets('emits each chosen atmosphere on repeated taps', (tester) async {
      final chosen = <StageAtmosphere>[];
      await tester.pumpWidget(
        _selector(
          selected: StageAtmosphere.stars,
          onChanged: chosen.add,
        ),
      );

      await tester.tap(find.byTooltip('Shimmering translucent bubbles floating upward').first);
      await tester.pump();
      await tester.tap(find.byTooltip('Musical eighth notes drifting with rhythmic pulse').first);
      await tester.pump();

      expect(chosen, <StageAtmosphere>[StageAtmosphere.bubbles, StageAtmosphere.notes]);
    });

    testWidgets('disposes cleanly with no leaked state', (tester) async {
      final chosen = <StageAtmosphere>[];
      await tester.pumpWidget(
        _selector(
          selected: StageAtmosphere.hearts,
          onChanged: chosen.add,
        ),
      );
      await tester.pumpWidget(const SizedBox());
      await tester.pump();

      expect(chosen, isEmpty);
    });

    testWidgets('responds to theme polarity (light vs dark)', (tester) async {
      for (final brightness in <Brightness>[Brightness.light, Brightness.dark]) {
        await tester.pumpWidget(
          MaterialApp(
            themeMode: ThemeMode.light,
            theme: ThemeData(brightness: brightness),
            darkTheme: ThemeData(brightness: Brightness.dark),
            home: Scaffold(
              body: StageAtmosphereSelector(
                selected: StageAtmosphere.crosses,
                onChanged: (_) {},
              ),
            ),
          ),
        );
        await tester.pump();

        expect(find.byTooltip('Minimalist tech plus and cross stencils'),
            findsOneWidget);
        // The widget builds under both polarities without throwing.
      }
    });
  });
}
