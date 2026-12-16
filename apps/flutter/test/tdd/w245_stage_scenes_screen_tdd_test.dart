// SPDX-License-Identifier: MIT

// W245: uncovered branches of StageScenesScreen — empty library, Clear
// active (deactivate) global/per-card, typed + generic error surfacing,
// and mounted guards when the widget unmounts mid-mutation.
// No platform channel: imagePicker is injected (null/''/missing/throwing).

import 'dart:async';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';
import 'package:anima_control/features/stage/stage_scene_manager.dart';
import 'package:anima_control/features/stage/stage_scenes_screen.dart';

// The screen's mutations do real filesystem I/O, which must run outside the
// fake-async zone (mirrors stage_scene_management_test.dart); bounded pumps
// only, since the indeterminate progress indicator never settles.
Future<void> _flush(WidgetTester tester) async {
  for (var i = 0; i < 200; i++) {
    await tester.runAsync(
      () => Future<void>.delayed(const Duration(milliseconds: 10)),
    );
    await tester.pump();
    final buttons = find.byType(FilledButton);
    if (i >= 4 &&
        buttons.evaluate().isNotEmpty &&
        tester.widget<FilledButton>(buttons.first).onPressed != null) {
      break;
    }
  }
  await tester.pump(const Duration(milliseconds: 100));
}

Finder _clearActive() => find.widgetWithText(TextButton, 'Clear active');

void main() {
  late Directory temp;

  setUp(() async {
    temp = await Directory.systemTemp.createTemp('w245-stage-scenes-');
  });

  tearDown(() async {
    if (await temp.exists()) await temp.delete(recursive: true);
  });

  testWidgets('empty library shows No scenes yet and disables Clear active', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    // Not loaded / never seeded: entries empty.
    await tester.pumpWidget(
      MaterialApp(home: StageScenesScreen(store: store)),
    );
    await tester.pump();

    expect(store.entries, isEmpty);
    expect(find.text('No scenes yet'), findsOneWidget);
    expect(find.text('Add tint'), findsOneWidget);
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNull);
    expect(tester.takeException(), isNull);
  });

  testWidgets('Clear active deactivates global scene and notifies callbacks', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final entry = (await tester.runAsync(() => store.add(tint: '#111111')))!;
    await tester.runAsync(() => store.activate(entry.id));
    expect(store.activeId, entry.id);

    var changed = 0;
    final selections = <String?>[];
    await tester.pumpWidget(
      MaterialApp(
        home: StageScenesScreen(
          store: store,
          onChanged: () => changed++,
          onSelectionChanged: selections.add,
        ),
      ),
    );
    await _flush(tester);
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNotNull);

    await tester.tap(_clearActive());
    await _flush(tester);

    expect(store.activeId, isNull);
    expect(store.entries, hasLength(1));
    expect(changed, 1);
    expect(selections, <String?>[null]);
    // Now nothing active: button disables again, Activate reappears.
    expect(tester.widget<TextButton>(_clearActive()).onPressed, isNull);
    expect(find.text('Activate'), findsOneWidget);
    expect(find.text('No scenes yet'), findsNothing);
  });

  testWidgets('Clear active for a card leaves global and other card intact', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final a = (await tester.runAsync(() => store.add(tint: '#111111')))!;
    final b = (await tester.runAsync(() => store.add(tint: '#222222')))!;
    await tester.runAsync(() => store.activate(a.id));
    await tester.runAsync(() => store.activate(a.id, cardId: 'card-1'));
    await tester.runAsync(() => store.activate(b.id, cardId: 'card-2'));

    final selections = <String?>[];
    await tester.pumpWidget(
      MaterialApp(
        home: StageScenesScreen(
          store: store,
          cardId: 'card-1',
          onSelectionChanged: selections.add,
        ),
      ),
    );
    await _flush(tester);

    await tester.tap(_clearActive());
    await _flush(tester);

    expect(store.activeForCard('card-1'), isNull);
    expect(store.activeForCard('card-2'), b.id);
    expect(store.activeId, a.id);
    expect(selections, <String?>[null]);
  });

  testWidgets(
    'missing picked image surfaces typed StageBackgroundException text',
    (tester) async {
      final store = StageSceneStore(storageDirectory: temp);
      final missing =
          '${temp.path}${Platform.pathSeparator}missing.png';
      await tester.pumpWidget(
        MaterialApp(
          home: StageScenesScreen(
            store: store,
            imagePicker: () async => missing,
          ),
        ),
      );
      await _flush(tester);
      await tester.tap(find.text('Add image'));
      await _flush(tester);

      expect(
        find.textContaining('StageBackgroundException(missing-background)'),
        findsOneWidget,
      );
      expect(find.text('No scenes yet'), findsOneWidget);
      expect(store.entries, isEmpty);
      // Busy cleared after error: Add tint is enabled again.
      final addTint = tester.widget<FilledButton>(
        find.widgetWithText(FilledButton, 'Add tint'),
      );
      expect(addTint.onPressed, isNotNull);
    },
  );

  testWidgets('generic picker failure shows generic error text', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    await tester.pumpWidget(
      MaterialApp(
        home: StageScenesScreen(
          store: store,
          imagePicker: () async => throw StateError('no plugin'),
        ),
      ),
    );
    await _flush(tester);
    await tester.tap(find.text('Add image'));
    await _flush(tester);

    expect(find.text('The scene could not be updated.'), findsOneWidget);
    expect(find.textContaining('no plugin'), findsNothing);
    expect(store.entries, isEmpty);
  });

  testWidgets('empty-string picker result adds nothing and shows no error', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    await tester.pumpWidget(
      MaterialApp(
        home: StageScenesScreen(store: store, imagePicker: () async => ''),
      ),
    );
    await _flush(tester);
    await tester.tap(find.text('Add image'));
    await _flush(tester);

    expect(store.entries, isEmpty);
    expect(find.text('No scenes yet'), findsOneWidget);
    expect(find.text('The scene could not be updated.'), findsNothing);
  });

  testWidgets('unmount before picker completes skips onChanged (success path)', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final gate = Completer<String?>();
    var changed = 0;
    await tester.pumpWidget(
      MaterialApp(
        home: StageScenesScreen(
          store: store,
          imagePicker: () => gate.future,
          onChanged: () => changed++,
        ),
      ),
    );
    await _flush(tester);
    await tester.tap(find.text('Add image'));
    await tester.pump();

    // Unmount while _mutate awaits the picker.
    await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
    gate.complete(null);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 10));

    expect(changed, 0);
    expect(store.entries, isEmpty);
    expect(tester.takeException(), isNull);
  });

  testWidgets('unmount before picker throws skips setState (error path)', (
    tester,
  ) async {
    final store = StageSceneStore(storageDirectory: temp);
    final gate = Completer<String?>();
    await tester.pumpWidget(
      MaterialApp(
        home: StageScenesScreen(
          store: store,
          imagePicker: () => gate.future,
        ),
      ),
    );
    await _flush(tester);
    await tester.tap(find.text('Add image'));
    await tester.pump();

    await tester.pumpWidget(const MaterialApp(home: SizedBox.shrink()));
    gate.completeError(StateError('late failure'));
    // Let the caught error reach the mounted guard.
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 10));

    expect(store.entries, isEmpty);
    expect(find.text('The scene could not be updated.'), findsNothing);
    expect(tester.takeException(), isNull);
  });
}
