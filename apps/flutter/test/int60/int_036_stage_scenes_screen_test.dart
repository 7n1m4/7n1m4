// SPDX-License-Identifier: MIT

// Deterministic widget integration tests for StageScenesScreen:
// - builtin scene listing (both bundled scenes appear, nothing active)
// - selecting an active tint scene (global) and clearing it
// - selecting an active image scene (global)
// - updating the active card scene binding (per-card, independent of global)
// - removing a custom scene while active (selection cleared / fallback)
// - removing a non-active custom scene (active selection intact)
// - isolated temp storage directory round-trip (scenes.json + builtins)
// No platform channel: imagePicker is injected; store writes to a temp dir.
//
// NOTICE: every filesystem touch (image creation, store.add/load) must run
// inside tester.runAsync. Under testWidgets' fake-async zone, dart:io
// futures never complete and the test hangs; plain fake-async IO deadlocks.
//
// Note: StageScenesScreen does not load the store itself — the hosting shell
// calls StageSceneStore.load. Tests therefore load the store before pumping.

import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';
import 'package:anima_control/features/stage/stage_scenes_screen.dart';
import 'package:anima_control/l10n/app_localizations.dart';

/// Pump once the screen's top action buttons are interactive, letting any
/// in-flight async store mutation (activate/add/remove) complete first.
Future<void> _settle(WidgetTester tester) async {
  for (var i = 0; i < 20; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 10)),
    );
    await tester.pump();
  }
  await tester.pump(const Duration(milliseconds: 50));
}

/// Future-scene entry finder scoped by the ListTile's ValueKey(entry.id).
Finder _entry(String id) => find.byKey(ValueKey<String>(id));

/// The Activate button inside a given scene entry's row.
Finder _activate(String id) =>
    find.descendant(of: _entry(id), matching: find.text('Activate'));

/// The Clear active text button.
Finder _clearActive() => find.widgetWithText(TextButton, 'Clear active');

/// Writes a tiny PNG-looking fixture into [dir] inside [tester]'s real-async
/// zone (fake-async dart:io never completes).
Future<File> _imageFile(
  WidgetTester tester,
  Directory dir,
  String name,
) async {
  final file = await tester.runAsync(() async {
    final created = File('${dir.path}${Platform.pathSeparator}$name');
    await created.writeAsBytes(
      <int>[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A],
    );
    return created;
  });
  return file!;
}

Future<StageSceneStore> _pumpScreen(
  WidgetTester tester, {
  required StageSceneStore store,
  String? cardId,
  bool imagePickerAvailable = false,
  ValueChanged<String?>? onSelectionChanged,
}) async {
  await tester.runAsync(() => store.load());
  await tester.pumpWidget(
    MaterialApp(
      localizationsDelegates: AppLocalizations.localizationsDelegates,
      supportedLocales: AppLocalizations.supportedLocales,
      home: StageScenesScreen(
        store: store,
        cardId: cardId,
        imagePickerAvailable: imagePickerAvailable,
        onSelectionChanged: onSelectionChanged,
      ),
    ),
  );
  await _settle(tester);
  return store;
}

void main() {
  late Directory temp;

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('int60-stage-scenes-');
  });

  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  testWidgets('builtin scenes are listed and nothing is active', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    await _pumpScreen(tester, store: store);

    expect(find.text('Cozy tea corner in pastel hues'), findsOneWidget);
    expect(find.text('Cute streaming room with pastel decor'), findsOneWidget);
    expect(find.text('No scenes yet'), findsNothing);
    expect(store.entries, hasLength(2));
    expect(store.activeId, isNull);
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNull);
    expect(tester.takeException(), isNull);
  });

  testWidgets('activating a tint scene marks it active globally', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => store.add(tint: '#171717')))!;
    await _pumpScreen(tester, store: store);

    expect(store.activeId, isNull);
    await tester.tap(_activate(entry.id));
    await _settle(tester);

    expect(store.activeId, entry.id);
    expect(
      find.descendant(
        of: _entry(entry.id),
        matching: find.byIcon(Icons.check_circle),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(of: _entry(entry.id), matching: find.text('Activate')),
      findsNothing,
    );
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNotNull);

    // Clear active falls back to no selection.
    await tester.tap(_clearActive());
    await _settle(tester);
    expect(store.activeId, isNull);
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNull);
    expect(_activate(entry.id), findsOneWidget);
    expect(tester.takeException(), isNull);
  });

  testWidgets('activating an image scene marks it active globally', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final image = await _imageFile(tester, temp, 'scene-a.png');
    final entry = (await tester.runAsync(
      () => store.add(imagePath: image.path),
    ))!;
    await _pumpScreen(tester, store: store, imagePickerAvailable: true);

    await tester.tap(_activate(entry.id));
    await _settle(tester);

    expect(store.activeId, entry.id);
    expect(store.activeBackground.kind, StageBackgroundKind.image);
    expect(store.activeBackground.imagePath, image.path);
    expect(
      find.descendant(
        of: _entry(entry.id),
        matching: find.byIcon(Icons.check_circle),
      ),
      findsOneWidget,
    );
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'per-card scene binding is independent of the global selection',
    (tester) async {
      final store = StageSceneStore(storageDirectory: temp);
      final a = (await tester.runAsync(() => store.add(tint: '#111111')))!;
      final b = (await tester.runAsync(() => store.add(tint: '#222222')))!;
      await tester.runAsync(() => store.activate(a.id));
      expect(store.activeId, a.id);

      final cardSelections = <String?>[];
      await _pumpScreen(
        tester,
        store: store,
        cardId: 'card-1',
        onSelectionChanged: cardSelections.add,
      );

      // Neither scene is active for card-1 yet; activating b binds card-1 to b.
      await tester.tap(_activate(b.id));
      await _settle(tester);

      expect(store.activeForCard('card-1'), b.id);
      expect(store.activeId, a.id); // global untouched
      expect(
        find.descendant(
          of: _entry(b.id),
          matching: find.byIcon(Icons.check_circle),
        ),
        findsOneWidget,
      );

      // Switching the card binding back to a leaves global as a.
      await tester.tap(_activate(a.id));
      await _settle(tester);
      expect(store.activeForCard('card-1'), a.id);
      expect(store.activeId, a.id);
      expect(cardSelections, <String?>[b.id, a.id]);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('removing the active scene clears the selection', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => store.add(tint: '#111111')))!;
    await tester.runAsync(() => store.activate(entry.id));
    expect(store.activeId, entry.id);

    final selections = <String?>[];
    await _pumpScreen(
      tester,
      store: store,
      onSelectionChanged: selections.add,
    );

    await tester.tap(
      find.descendant(
        of: _entry(entry.id),
        matching: find.byTooltip('Remove scene'),
      ),
    );
    await _settle(tester);

    expect(store.activeId, isNull);
    expect(store.entryFor(entry.id), isNull);
    // The two builtin scenes remain in the library.
    expect(store.entries, hasLength(2));
    expect(selections, <String?>[null]);
    expect(find.text('No scenes yet'), findsNothing);
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNull);
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'removing a non-active scene leaves the active selection intact',
    (tester) async {
      final store = StageSceneStore(storageDirectory: temp);
      final a = (await tester.runAsync(() => store.add(tint: '#111111')))!;
      final b = (await tester.runAsync(() => store.add(tint: '#222222')))!;
      await tester.runAsync(() => store.activate(a.id));
      expect(store.activeId, a.id);

      await _pumpScreen(tester, store: store);

      await tester.tap(
        find.descendant(
          of: _entry(b.id),
          matching: find.byTooltip('Remove scene'),
        ),
      );
      await _settle(tester);

      expect(store.entryFor(b.id), isNull);
      // Custom b is gone; the two builtins and active a remain.
      expect(store.entries, hasLength(3));
      expect(store.activeId, a.id);
      expect(
        find.descendant(
          of: _entry(a.id),
          matching: find.byIcon(Icons.check_circle),
        ),
        findsOneWidget,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'a builtin image scene can be selected as the active backdrop',
    (tester) async {
      final store = StageSceneStore(storageDirectory: temp);
      await tester.runAsync(() => store.add(tint: '#abcdef'));
      await _pumpScreen(tester, store: store);

      expect(store.entries, hasLength(3));
      final builtin = store.entries.firstWhere(
        (entry) => entry.id.startsWith('builtin:'),
        orElse: () => throw StateError('builtin scene missing'),
      );
      await tester.tap(_activate(builtin.id));
      await _settle(tester);

      expect(store.activeId, builtin.id);
      expect(store.activeBackground.kind, StageBackgroundKind.image);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'the library round-trips through the isolated temp storage directory',
    (tester) async {
      final store = StageSceneStore(storageDirectory: temp);
      await tester.runAsync(() => store.load());
      final entry = (await tester.runAsync(
        () => store.add(tint: '#334455'),
      ))!;
      await tester.runAsync(() => store.activate(entry.id));

      // Everything lives inside the injected temp directory only. All
      // filesystem reads run inside tester.runAsync (fake-async IO hangs).
      final libraryFile = File(
        '${temp.path}${Platform.pathSeparator}scenes.json',
      );
      expect(
        await tester.runAsync(() => libraryFile.exists()),
        isTrue,
      );
      final builtinsDir = Directory(
        '${temp.path}${Platform.pathSeparator}builtins',
      );
      expect(
        await tester.runAsync(() => builtinsDir.exists()),
        isTrue,
      );
      expect(
        await tester.runAsync(
          () async => builtinsDir
              .listSync()
              .whereType<File>()
              .map((file) => file.path)
              .toList(),
        ),
        containsAll(<String>[
          '${builtinsDir.path}${Platform.pathSeparator}cozy-tea-corner-in-pastel-hues.jpg',
          '${builtinsDir.path}${Platform.pathSeparator}cute-streaming-room-with-pastel-decor.jpg',
        ]),
      );

      // A fresh store on the same directory restores entries and selection.
      final reloaded = StageSceneStore(storageDirectory: temp);
      await tester.runAsync(() => reloaded.load());
      expect(reloaded.entries, hasLength(3));
      expect(reloaded.entryFor(entry.id), isNotNull);
      expect(reloaded.activeId, entry.id);
      // activeForCard is per-card-only; a card without its own binding falls
      // back to the library-wide selection through activeFor.
      expect(reloaded.activeForCard('card-x'), isNull);
      expect(reloaded.activeFor('card-x'), entry.id);
      expect(tester.takeException(), isNull);
    },
  );
}