// SPDX-License-Identifier: MIT

// Hermetic coverage for ModelExploreScreen (W185).
//
// The screen is a static spotlight catalogue: no daemon RPC, no async
// loading, and no search field. Its only branches are the format filter
// (all/vrm/live2d/spine/mmd), the visible-entry list, and tapping an entry
// through the injectable `launch` callback (success / false / throw /
// unmounted-while-pending).
//
// Unreachable through the UI, documented rather than faked:
//  * `visible.isEmpty` ("No models in this format.") — every filter format
//    has at least two hardcoded entries, so no chip can produce an empty list.
//  * `Uri.tryParse(entry.downloadUrl) == null` — every hardcoded downloadUrl
//    parses.
//  * The default `_launchExternal` (url_launcher platform channel) — would
//    try to open a real browser; all tests inject a recording launcher.
//    The injectable path covers the same `_open` logic.

import 'dart:async';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/features/models/model_explore_screen.dart';

/// Pinned independently of production's private catalogue: a typo in a
/// name, subtitle, or download URL must fail here.
const List<
  ({
    String id,
    String name,
    String format,
    String formatLabel,
    String source,
    String description,
    String url,
  })
> expectedModels = <({
  String id,
  String name,
  String format,
  String formatLabel,
  String source,
  String description,
  String url,
})>[
  (
    id: 'vroid-you-canaria',
    name: 'You Canaria',
    format: 'vrm',
    formatLabel: 'VRM (3D)',
    source: 'VRoid Hub',
    description: 'Canary themed anime 3D companion avatar in VRM format.',
    url:
        'https://hub.vroid.com/en/characters/8296139918079963140/models/768260972038234419',
  ),
  (
    id: 'vroid-sunna',
    name: 'SUNNA (Tea Break)',
    format: 'vrm',
    formatLabel: 'VRM (3D)',
    source: 'VRoid Hub',
    description: 'Anime girl 3D companion avatar, afternoon tea theme.',
    url:
        'https://hub.vroid.com/en/characters/9068578537763345614/models/5954634722265640249',
  ),
  (
    id: 'kofi-dg-sheli',
    name: 'Sheli (Snow Leopard)',
    format: 'live2d',
    formatLabel: 'Live2D (.model3.json)',
    source: 'DG Studio (Ko-fi)',
    description: 'Snow leopard kemonomimi Live2D model (free to try).',
    url: 'https://ko-fi.com/s/d38a69fa43',
  ),
  (
    id: 'itch-garnet',
    name: 'Garnet',
    format: 'live2d',
    formatLabel: 'Live2D (.model3.json)',
    source: 'itch.io',
    description: 'Free animated anime girl Live2D companion model.',
    url: 'https://salmon-snake.itch.io/garnet-live2d-a-free-model',
  ),
  (
    id: 'steam-nikke-c491',
    name: 'NIKKE Auto c491',
    format: 'spine',
    formatLabel: 'Spine (.lpk)',
    source: 'Steam Workshop',
    description: 'Goddess of Victory: Nikke animated Spine character avatar.',
    url:
        'https://steamcommunity.com/sharedfiles/filedetails/?id=3259384997',
  ),
  (
    id: 'steam-nikke-sora',
    name: '[NIKKE] Sora Spring Flight (Alt)',
    format: 'spine',
    formatLabel: 'Spine (.lpk)',
    source: 'Steam Workshop',
    description:
        'Goddess of Victory: Nikke - Sora Spring Flight animated Spine avatar.',
    url:
        'https://steamcommunity.com/sharedfiles/filedetails/?id=3714446785',
  ),
  (
    id: 'hololive-gura',
    name: 'Gawr Gura',
    format: 'mmd',
    formatLabel: 'MMD (.pmx)',
    source: 'VChaVCha',
    description: 'Hololive English -Myth- 3D model.',
    url:
        'https://drive.google.com/file/d/19W5SARdBDbsqe3ViERk3SRhtIHHpmTBq/view?usp=drive_link',
  ),
  (
    id: 'hololive-baelz',
    name: 'Hakos Baelz',
    format: 'mmd',
    formatLabel: 'MMD (.pmx)',
    source: 'NicoNico 3D / VChaVCha',
    description: 'Hololive English -Council- 3D model.',
    url: 'https://3d.nicovideo.jp/works/td94990',
  ),
];

const List<({String format, String label})> expectedFilters =
    <({String format, String label})>[
      (format: 'all', label: 'All Formats'),
      (format: 'vrm', label: 'VRM (3D)'),
      (format: 'live2d', label: 'Live2D (2D)'),
      (format: 'spine', label: 'Spine (2D)'),
      (format: 'mmd', label: 'MMD'),
    ];

Future<void> _pumpScreen(
  WidgetTester tester, {
  Future<bool> Function(Uri url)? launch,
}) async {
  tester.view.physicalSize = const Size(900, 2600);
  tester.view.devicePixelRatio = 1;
  addTearDown(tester.view.reset);
  await tester.pumpWidget(
    MaterialApp(
      home: ModelExploreScreen(
        launch: launch ?? (Uri url) async => true,
      ),
    ),
  );
  await tester.pump();
}

Finder _entry(String id) => find.byKey(ValueKey<String>('explore-model-$id'));
Finder _chip(String format) =>
    find.byKey(ValueKey<String>('explore-filter-$format'));
Finder _status() => find.byKey(const Key('explore-status'));

bool _chipSelected(WidgetTester tester, String format) =>
    tester.widget<ChoiceChip>(_chip(format)).selected;

void _expectVisible(
  WidgetTester tester,
  Iterable<({String id, String name})> models,
) {
  final ids = models.map((m) => m.id).toList();
  for (final model in models) {
    expect(_entry(model.id), findsOneWidget, reason: model.id);
    expect(find.text(model.name), findsOneWidget, reason: model.name);
  }
  for (final other in expectedModels) {
    if (!ids.contains(other.id)) {
      expect(_entry(other.id), findsNothing, reason: other.id);
      expect(find.text(other.name), findsNothing, reason: other.name);
    }
  }
}

void main() {
  group('initial render (all filter)', () {
    testWidgets('renders app bar, intro copy, and no status', (tester) async {
      final launched = <Uri>[];
      await _pumpScreen(
        tester,
        launch: (url) async {
          launched.add(url);
          return true;
        },
      );

      expect(find.text('Discover Avatars'), findsOneWidget);
      expect(
        find.text(
          'Explore community archives, external repositories, and free '
          'model libraries for VRM, Live2D, Spine, and MMD. Entries open '
          'their source download page in your browser.',
        ),
        findsOneWidget,
      );
      expect(_status(), findsNothing);
      expect(launched, isEmpty);
      expect(find.byType(ListTile), findsNWidgets(expectedModels.length));
    });

    testWidgets('renders every spotlight entry with subtitle and icons', (
      tester,
    ) async {
      await _pumpScreen(tester);

      _expectVisible(
        tester,
        expectedModels.map((m) => (id: m.id, name: m.name)),
      );
      for (final model in expectedModels) {
        expect(
          find.text(
            '${model.formatLabel} · ${model.source}\n${model.description}',
          ),
          findsOneWidget,
          reason: model.id,
        );
        final tile = tester.widget<ListTile>(_entry(model.id));
        expect(tile.leading, isA<Icon>(), reason: model.id);
        expect(
          (tile.leading as Icon).icon,
          Icons.public_outlined,
          reason: model.id,
        );
        expect(tile.trailing, isA<Icon>(), reason: model.id);
        expect(
          (tile.trailing as Icon).icon,
          Icons.open_in_new,
          reason: model.id,
        );
        expect(tile.onTap, isNotNull, reason: model.id);
      }
    });

    testWidgets('renders all filter chips with All selected by default', (
      tester,
    ) async {
      await _pumpScreen(tester);

      expect(find.byType(ChoiceChip), findsNWidgets(expectedFilters.length));
      for (final filter in expectedFilters) {
        expect(find.text(filter.label), findsOneWidget, reason: filter.label);
        expect(
          _chipSelected(tester, filter.format),
          filter.format == 'all',
          reason: filter.format,
        );
      }
    });
  });

  group('format filters', () {
    for (final filter in expectedFilters.where((f) => f.format != 'all')) {
      testWidgets('${filter.format} chip shows only ${filter.label} entries', (
        tester,
      ) async {
        await _pumpScreen(tester);
        final expected = expectedModels
            .where((m) => m.format == filter.format)
            .toList();

        await tester.tap(_chip(filter.format));
        await tester.pump();

        _expectVisible(
          tester,
          expected.map((m) => (id: m.id, name: m.name)),
        );
        expect(_chipSelected(tester, filter.format), isTrue);
        expect(_chipSelected(tester, 'all'), isFalse);
        expect(
          find.byType(ListTile),
          findsNWidgets(expected.length),
        );
        // The empty-state tile is never shown for a populated format.
        expect(find.text('No models in this format.'), findsNothing);
      });
    }

    testWidgets('switching filters replaces the visible set each time', (
      tester,
    ) async {
      await _pumpScreen(tester);

      await tester.tap(_chip('vrm'));
      await tester.pump();
      _expectVisible(
        tester,
        expectedModels
            .where((m) => m.format == 'vrm')
            .map((m) => (id: m.id, name: m.name)),
      );

      await tester.tap(_chip('mmd'));
      await tester.pump();
      _expectVisible(
        tester,
        expectedModels
            .where((m) => m.format == 'mmd')
            .map((m) => (id: m.id, name: m.name)),
      );
      expect(_chipSelected(tester, 'mmd'), isTrue);
      expect(_chipSelected(tester, 'vrm'), isFalse);
    });

    testWidgets('returning to All Formats restores the full list', (
      tester,
    ) async {
      await _pumpScreen(tester);

      await tester.tap(_chip('spine'));
      await tester.pump();
      _expectVisible(
        tester,
        expectedModels
            .where((m) => m.format == 'spine')
            .map((m) => (id: m.id, name: m.name)),
      );

      await tester.tap(_chip('all'));
      await tester.pump();

      _expectVisible(
        tester,
        expectedModels.map((m) => (id: m.id, name: m.name)),
      );
      expect(_chipSelected(tester, 'all'), isTrue);
      expect(_chipSelected(tester, 'spine'), isFalse);
    });

    testWidgets('reselecting the active filter keeps its entries', (
      tester,
    ) async {
      await _pumpScreen(tester);

      await tester.tap(_chip('live2d'));
      await tester.pump();
      await tester.tap(_chip('live2d'));
      await tester.pump();

      _expectVisible(
        tester,
        expectedModels
            .where((m) => m.format == 'live2d')
            .map((m) => (id: m.id, name: m.name)),
      );
      expect(_chipSelected(tester, 'live2d'), isTrue);
    });
  });

  group('opening an entry', () {
    testWidgets('each entry launches its exact canonical URL', (tester) async {
      final launched = <Uri>[];
      await _pumpScreen(
        tester,
        launch: (url) async {
          launched.add(url);
          return true;
        },
      );

      for (final model in expectedModels) {
        await tester.ensureVisible(_entry(model.id));
        await tester.tap(_entry(model.id));
        await tester.pump();
        expect(launched, <Uri>[Uri.parse(model.url)], reason: model.id);
        expect(
          find.text('Opened the download page for ${model.name}.'),
          findsOneWidget,
          reason: model.id,
        );
        launched.clear();
      }
    });

    testWidgets('launch returning false shows the could-not-open status', (
      tester,
    ) async {
      final launched = <Uri>[];
      await _pumpScreen(
        tester,
        launch: (url) async {
          launched.add(url);
          return false;
        },
      );

      await tester.tap(_entry('vroid-you-canaria'));
      await tester.pump();

      expect(launched, <Uri>[Uri.parse(expectedModels.first.url)]);
      expect(_status(), findsOneWidget);
      expect(
        find.text('Could not open the download page for You Canaria.'),
        findsOneWidget,
      );
      expect(
        find.text('Opened the download page for You Canaria.'),
        findsNothing,
      );
    });

    testWidgets('a throwing launcher is caught as could-not-open', (
      tester,
    ) async {
      var calls = 0;
      await _pumpScreen(
        tester,
        launch: (url) async {
          calls++;
          throw StateError('no browser available');
        },
      );

      await tester.tap(_entry('itch-garnet'));
      await tester.pump();

      expect(calls, 1);
      expect(
        find.text('Could not open the download page for Garnet.'),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
    });

    testWidgets('status stays hidden while the launch is pending', (
      tester,
    ) async {
      final pending = Completer<bool>();
      final launched = <Uri>[];
      addTearDown(() {
        if (!pending.isCompleted) pending.complete(false);
      });
      await _pumpScreen(
        tester,
        launch: (url) {
          launched.add(url);
          return pending.future;
        },
      );

      await tester.tap(_entry('hololive-gura'));
      await tester.pump();

      expect(launched, <Uri>[Uri.parse(expectedModels[6].url)]);
      expect(_status(), findsNothing);

      pending.complete(true);
      await tester.pump();
      expect(
        find.text('Opened the download page for Gawr Gura.'),
        findsOneWidget,
      );
    });

    testWidgets('a later tap replaces the previous status text', (
      tester,
    ) async {
      var shouldOpen = true;
      await _pumpScreen(tester, launch: (url) async => shouldOpen);

      await tester.ensureVisible(_entry('vroid-sunna'));
      await tester.tap(_entry('vroid-sunna'));
      await tester.pump();
      expect(
        find.text('Opened the download page for SUNNA (Tea Break).'),
        findsOneWidget,
      );

      shouldOpen = false;
      await tester.ensureVisible(_entry('hololive-baelz'));
      await tester.tap(_entry('hololive-baelz'));
      await tester.pump();

      expect(_status(), findsOneWidget);
      expect(
        find.text('Could not open the download page for Hakos Baelz.'),
        findsOneWidget,
      );
      expect(
        find.text('Opened the download page for SUNNA (Tea Break).'),
        findsNothing,
      );
    });

    testWidgets('status survives a filter change', (tester) async {
      await _pumpScreen(tester);

      await tester.tap(_entry('vroid-you-canaria'));
      await tester.pump();
      expect(
        find.text('Opened the download page for You Canaria.'),
        findsOneWidget,
      );

      await tester.tap(_chip('mmd'));
      await tester.pump();

      expect(
        find.text('Opened the download page for You Canaria.'),
        findsOneWidget,
      );
      _expectVisible(
        tester,
        expectedModels
            .where((m) => m.format == 'mmd')
            .map((m) => (id: m.id, name: m.name)),
      );
    });

    testWidgets('filtered entries still launch their own URLs', (
      tester,
    ) async {
      final launched = <Uri>[];
      await _pumpScreen(
        tester,
        launch: (url) async {
          launched.add(url);
          return true;
        },
      );

      await tester.tap(_chip('live2d'));
      await tester.pump();
      await tester.tap(_entry('kofi-dg-sheli'));
      await tester.pump();

      expect(launched, <Uri>[Uri.parse(expectedModels[2].url)]);
      expect(
        find.text('Opened the download page for Sheli (Snow Leopard).'),
        findsOneWidget,
      );
    });

    testWidgets('unmounting while a launch is pending drops the result', (
      tester,
    ) async {
      final pending = Completer<bool>();
      addTearDown(() {
        if (!pending.isCompleted) pending.complete(false);
      });
      await _pumpScreen(tester, launch: (url) => pending.future);

      await tester.tap(_entry('steam-nikke-c491'));
      await tester.pump();
      expect(_status(), findsNothing);

      await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
      expect(find.byType(ModelExploreScreen), findsNothing);

      // Completing after unmount must not setState on a defunct element.
      pending.complete(true);
      await tester.pump();

      expect(tester.takeException(), isNull);
      expect(find.byType(ModelExploreScreen), findsNothing);
      expect(_status(), findsNothing);
    });
  });
}
