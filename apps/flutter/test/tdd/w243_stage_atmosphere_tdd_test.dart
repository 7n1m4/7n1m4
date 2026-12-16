// SPDX-License-Identifier: MIT
// Hardening for stage_atmosphere: edge ids, exact per-preset meta,
// enum<->catalog alignment, and selector chip selection state.
// Complements test/stage_atmosphere_test.dart without duplicating its cases.

import 'package:anima_control/features/stage/stage_atmosphere.dart';
import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  group('atmosphereFromId edge ids', () {
    test('null, empty and whitespace ids map to null', () {
      expect(atmosphereFromId(null), isNull);
      expect(atmosphereFromId(''), isNull);
      expect(atmosphereFromId(' '), isNull);
      expect(atmosphereFromId(' none'), isNull);
      expect(atmosphereFromId('none '), isNull);
    });

    test('case variants and near-miss ids map to null', () {
      for (final id in <String>[
        'None',
        'NONE',
        'Hearts',
        'HEARTS',
        'Petals',
        'PETALS',
        'Stars',
        'Bubbles',
        'Crosses',
        'Notes',
        'petal',
        'heart',
        'star',
        'bubble',
        'note',
        'cross',
        'sakura',
        'melody',
        '0',
        'none\n',
      ]) {
        expect(atmosphereFromId(id), isNull, reason: id);
      }
    });

    test('every exact lowercase id maps to its enum value', () {
      final byId = <String, StageAtmosphere>{
        'none': StageAtmosphere.none,
        'hearts': StageAtmosphere.hearts,
        'petals': StageAtmosphere.petals,
        'stars': StageAtmosphere.stars,
        'bubbles': StageAtmosphere.bubbles,
        'crosses': StageAtmosphere.crosses,
        'notes': StageAtmosphere.notes,
      };
      byId.forEach((id, preset) {
        expect(atmosphereFromId(id), preset, reason: id);
      });
    });

    test('id -> preset -> id round-trips for every enum value', () {
      const expectedIds = <String>[
        'none',
        'hearts',
        'petals',
        'stars',
        'bubbles',
        'crosses',
        'notes',
      ];
      expect(StageAtmosphere.values.length, expectedIds.length);
      for (var i = 0; i < StageAtmosphere.values.length; i++) {
        final preset = StageAtmosphere.values[i];
        final id = atmosphereId(preset);
        expect(id, expectedIds[i], reason: '$preset');
        expect(atmosphereFromId(id), preset, reason: id);
        expect(atmosphereId(atmosphereFromId(id)!), id, reason: id);
      }
    });
  });

  group('atmosphereMeta exact fields per preset', () {
    // id, name, description in catalog order.
    const expected = <(StageAtmosphere, String, String, String)>[
      (
        StageAtmosphere.none,
        'none',
        'None',
        'Clean and static with no moving particles',
      ),
      (
        StageAtmosphere.hearts,
        'hearts',
        'Hearts',
        'Pastel floating hearts drifting upward with gentle sway',
      ),
      (
        StageAtmosphere.petals,
        'petals',
        'Sakura',
        'Soft pink cherry blossom petals drifting with the wind',
      ),
      (
        StageAtmosphere.stars,
        'stars',
        'Stars',
        'Twinkling 4-point diamond sparkles and star glints',
      ),
      (
        StageAtmosphere.bubbles,
        'bubbles',
        'Bubbles',
        'Shimmering translucent bubbles floating upward',
      ),
      (
        StageAtmosphere.crosses,
        'crosses',
        'Crosses',
        'Minimalist tech plus and cross stencils',
      ),
      (
        StageAtmosphere.notes,
        'notes',
        'Melody',
        'Musical eighth notes drifting with rhythmic pulse',
      ),
    ];

    test('each preset meta carries exact id, name and description', () {
      for (final (preset, id, name, description) in expected) {
        final meta = atmosphereMeta(preset);
        expect(meta.id, id, reason: '$preset id');
        expect(meta.name, name, reason: '$preset name');
        expect(meta.description, description, reason: '$preset description');
      }
    });

    test('meta ids, names and descriptions are pairwise distinct', () {
      final metas = StageAtmosphere.values.map(atmosphereMeta).toList();
      expect(metas.map((m) => m.id).toSet(), hasLength(metas.length));
      expect(metas.map((m) => m.name).toSet(), hasLength(metas.length));
      expect(
        metas.map((m) => m.description).toSet(),
        hasLength(metas.length),
      );
      for (final meta in metas) {
        expect(meta.description.isNotEmpty, isTrue, reason: meta.id);
        expect(meta.name.isNotEmpty, isTrue, reason: meta.id);
      }
    });

    test('none meta is the clean/static entry, not another preset', () {
      final none = atmosphereMeta(StageAtmosphere.none);
      expect(none.id, 'none');
      expect(none.name, 'None');
      expect(none.description, 'Clean and static with no moving particles');
      expect(atmosphereId(StageAtmosphere.none), 'none');
      expect(atmosphereFromId('none'), StageAtmosphere.none);
    });

    test('enum order aligns with catalog order and ids', () {
      expect(kAtmospherePresets.length, StageAtmosphere.values.length);
      for (var i = 0; i < StageAtmosphere.values.length; i++) {
        final preset = StageAtmosphere.values[i];
        expect(kAtmospherePresets[i].id, atmosphereId(preset), reason: '$preset');
        expect(identical(kAtmospherePresets[i], atmosphereMeta(preset)), isTrue);
      }
    });
  });

  group('StageAtmosphereSelector', () {
    Widget host(StageAtmosphere selected, ValueChanged<StageAtmosphere> cb) {
      return MaterialApp(
        home: Scaffold(
          body: StageAtmosphereSelector(selected: selected, onChanged: cb),
        ),
      );
    }

    testWidgets('renders one chip per preset with reference labels/tooltips', (
      tester,
    ) async {
      await tester.pumpWidget(host(StageAtmosphere.none, (_) {}));
      const labels = <String>[
        'None',
        'Hearts',
        'Sakura',
        'Stars',
        'Bubbles',
        'Crosses',
        'Melody',
      ];
      for (final label in labels) {
        expect(find.text(label), findsOneWidget, reason: label);
      }
      expect(find.byType(ChoiceChip), findsNWidgets(7));
      // Tooltip carries each meta description.
      for (final preset in StageAtmosphere.values) {
        final meta = atmosphereMeta(preset);
        expect(
          find.byWidgetPredicate(
            (w) => w is ChoiceChip && w.tooltip == meta.description,
          ),
          findsOneWidget,
          reason: meta.id,
        );
      }
    });

    testWidgets('only the selected preset chip is selected, per preset', (
      tester,
    ) async {
      for (final selected in StageAtmosphere.values) {
        await tester.pumpWidget(host(selected, (_) {}));
        final chips = tester.widgetList<ChoiceChip>(find.byType(ChoiceChip)).toList();
        expect(chips.length, StageAtmosphere.values.length);
        for (var i = 0; i < chips.length; i++) {
          expect(
            chips[i].selected,
            StageAtmosphere.values[i] == selected,
            reason: 'selected=$selected chip=${chips[i].label} index=$i',
          );
        }
      }
    });

    testWidgets('tapping each chip fires onChanged with that preset', (
      tester,
    ) async {
      final chosen = <StageAtmosphere>[];
      await tester.pumpWidget(host(StageAtmosphere.none, chosen.add));
      const labelsByPreset = <StageAtmosphere, String>{
        StageAtmosphere.hearts: 'Hearts',
        StageAtmosphere.petals: 'Sakura',
        StageAtmosphere.stars: 'Stars',
        StageAtmosphere.bubbles: 'Bubbles',
        StageAtmosphere.crosses: 'Crosses',
        StageAtmosphere.notes: 'Melody',
      };
      for (final entry in labelsByPreset.entries) {
        await tester.tap(find.text(entry.value));
        await tester.pump();
        expect(chosen.last, entry.key, reason: entry.value);
      }
      expect(chosen, labelsByPreset.keys.toList());
      // Tapping 'None' last reports none.
      await tester.tap(find.text('None'));
      await tester.pump();
      expect(chosen.last, StageAtmosphere.none);
      expect(chosen.length, 7);
    });

    testWidgets('tapping the already-selected chip still reports it', (
      tester,
    ) async {
      StageAtmosphere? chosen;
      await tester.pumpWidget(
        host(StageAtmosphere.stars, (p) => chosen = p),
      );
      await tester.tap(find.text('Stars'));
      await tester.pump();
      expect(chosen, StageAtmosphere.stars);
    });
  });
}
