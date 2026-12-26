// SPDX-License-Identifier: MIT

// Exercise the legacy avatar editor through its visible surface: load a
// crafted section, tap Save, and observe either the clamped settings.set
// write or the fail-closed error with no write at all.

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';

import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/legacy/settings/avatar_model_settings_editor.dart';

import '../support/fakes.dart';

const String _kInvalidError =
    'Some values are invalid. Check each field and try again.';

void main() {
  Map<String, dynamic> baseSections() => <String, dynamic>{
        'stage-model': <String, dynamic>{
          'modelId': 'vrm-1',
          'catalog': <Map<String, dynamic>>[],
          'extra': 'keep-stage',
        },
        'live2d': <String, dynamic>{
          'live2dFollowSpeed': 0.5,
          'live2dShadowEnabled': true,
          'extra': 'keep-live2d',
        },
        'spine': <String, dynamic>{
          'maxFps': 0,
          'renderScale': 1.0,
          'mixDuration': 0.2,
          'animationSpeed': 1.0,
          'idleAnimationEnabled': true,
          'scalePos': <String, dynamic>{'x': 0.0, 'y': 0.0, 'scale': 1.0},
          'extra': 'keep-spine',
        },
        'mmd': <String, dynamic>{
          'mmdIdleAnimationEnabled': true,
          'mmdRenderScale': 1.0,
          'extra': 'keep-mmd',
        },
        'positioning': <String, dynamic>{
          'models': <String, dynamic>{},
          'extra': 'keep-positioning',
        },
        'stage-window': <String, dynamic>{
          'visible': true,
          'extra': 'keep-window',
        },
      };

  Map<String, dynamic> withSection(
    String key,
    Map<String, dynamic> value,
  ) =>
      baseSections()..[key] = value;

  Future<({FakeChatClient client, Map<String, Map<String, dynamic>> writes})>
      pumpEditor(
    WidgetTester tester, {
    required Map<String, dynamic> sections,
  }) async {
    tester.view.physicalSize = const Size(1200, 3000);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);

    final writes = <String, Map<String, dynamic>>{};
    final client = FakeChatClient()
      ..onCall = (action, payload) {
        if (action == 'settings.get') {
          final section = payload!['section'] as String;
          return RpcReply(
            action: action,
            ok: true,
            data: <String, dynamic>{
              'settings': sections[section] ?? <String, dynamic>{},
            },
          );
        }
        return RpcReply(action: action, ok: true, data: <String, dynamic>{});
      }
      ..onSet = (section, settings) {
        writes[section] = settings;
      };
    addTearDown(client.dispose);

    await tester.pumpWidget(
      MaterialApp(home: AvatarModelSettingsEditor(client: client)),
    );
    await tester.pumpAndSettle();
    return (client: client, writes: writes);
  }

  Finder fieldByLabel(String label) =>
      find.byKey(ValueKey<String>('field-$label'));

  Future<void> tapSave(WidgetTester tester, String label) async {
    final button =
        tester.widget<FilledButton>(find.widgetWithText(FilledButton, label));
    expect(button.onPressed, isNotNull, reason: 'save $label must be enabled');
    button.onPressed!();
    await tester.pumpAndSettle();
  }

  Future<void> editField(
    WidgetTester tester,
    String label,
    String value,
  ) async {
    final finder = fieldByLabel(label);
    await tester.ensureVisible(finder);
    await tester.pumpAndSettle();
    await tester.enterText(finder, value);
    await tester.pumpAndSettle();
  }

  String fieldInitialValue(WidgetTester tester, String label) =>
      tester.widget<TextFormField>(fieldByLabel(label)).initialValue ?? '';

  // ------------------------------------------------------------------------
  // Widget smoke
  // ------------------------------------------------------------------------

  testWidgets('smoke: loaded editor shows title, labels and switches', (
    tester,
  ) async {
    await pumpEditor(tester, sections: baseSections());

    expect(find.text('Companion Avatars'), findsOneWidget);
    expect(find.text('Stage Model'), findsOneWidget);
    expect(find.text('Save stage model'), findsOneWidget);
    expect(fieldByLabel('Model id'), findsOneWidget);
    expect(fieldInitialValue(tester, 'Model id'), 'vrm-1');
    expect(find.text('Idle animation'), findsWidgets);
    expect(find.byType(SwitchListTile), findsWidgets);
  });

  // ------------------------------------------------------------------------
  // stage-model: modelId present-but-not-String fails closed
  // ------------------------------------------------------------------------

  testWidgets('modelId present but not a String fails closed, no write', (
    tester,
  ) async {
    final result = await pumpEditor(
      tester,
      sections: withSection('stage-model', <String, dynamic>{
        'modelId': 42,
        'extra': 'keep-stage',
      }),
    );

    // _string falls back to '' for a non-String modelId.
    expect(fieldInitialValue(tester, 'Model id'), '');

    await tapSave(tester, 'Save stage model');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
    expect(result.client.lastSettingsWritten, isNull);
  });

  testWidgets('modelId absent passes and unknown keys round-trip', (
    tester,
  ) async {
    final result = await pumpEditor(
      tester,
      sections: withSection('stage-model', <String, dynamic>{
        'extra': 'keep-stage',
      }),
    );

    await tapSave(tester, 'Save stage model');

    expect(find.text(_kInvalidError), findsNothing);
    expect(result.writes['stage-model'], <String, dynamic>{
      'extra': 'keep-stage',
    });
  });

  // ------------------------------------------------------------------------
  // spine / mmd / live2d / stage-window bool checks
  // ------------------------------------------------------------------------

  testWidgets('spine idleAnimationEnabled non-bool fails closed', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['idleAnimationEnabled'] =
        'yes';
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
  });

  testWidgets('spine idleAnimationEnabled absent passes untouched', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)
        .remove('idleAnimationEnabled');
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(find.text(_kInvalidError), findsNothing);
    expect(
      result.writes['spine']!.containsKey('idleAnimationEnabled'),
      isFalse,
      reason: 'absent bool must not be injected on save',
    );
  });

  testWidgets('mmd mmdIdleAnimationEnabled non-bool fails closed', (
    tester,
  ) async {
    final result = await pumpEditor(
      tester,
      sections: withSection('mmd', <String, dynamic>{
        'mmdIdleAnimationEnabled': 1,
        'mmdRenderScale': 1.0,
        'extra': 'keep-mmd',
      }),
    );

    await tapSave(tester, 'Save MMD');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
  });

  testWidgets('live2d non-bool shadow flag fails closed', (tester) async {
    final sections = baseSections();
    (sections['live2d'] as Map<String, dynamic>)['live2dShadowEnabled'] =
        'yes';
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Live2D');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
  });

  testWidgets('stage-window visible non-bool fails closed', (tester) async {
    final result = await pumpEditor(
      tester,
      sections: withSection('stage-window', <String, dynamic>{
        'visible': 'true',
        'extra': 'keep-window',
      }),
    );

    await tapSave(tester, 'Save stage window');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
  });

  // ------------------------------------------------------------------------
  // positioning: models present-but-not-Map fails closed; summaries
  // ------------------------------------------------------------------------

  testWidgets('positioning models present but not a Map fails closed', (
    tester,
  ) async {
    final result = await pumpEditor(
      tester,
      sections: withSection('positioning', <String, dynamic>{
        'models': 'not-a-map',
        'extra': 'keep-positioning',
      }),
    );

    expect(find.text('Per-model placements: 0'), findsOneWidget);

    await tapSave(tester, 'Save positioning');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
  });

  testWidgets('positioning summary counts a valid models map', (
    tester,
  ) async {
    final result = await pumpEditor(
      tester,
      sections: withSection('positioning', <String, dynamic>{
        'models': <String, dynamic>{'a': <String, dynamic>{}, 'b': <String, dynamic>{}},
        'extra': 'keep-positioning',
      }),
    );

    expect(find.text('Per-model placements: 2'), findsOneWidget);

    await tapSave(tester, 'Save positioning');

    expect(find.text(_kInvalidError), findsNothing);
    expect(result.writes['positioning']!['extra'], 'keep-positioning');
  });

  testWidgets('catalog summary counts a list, 0 for a non-list', (
    tester,
  ) async {
    await pumpEditor(
      tester,
      sections: withSection('stage-model', <String, dynamic>{
        'modelId': 'vrm-1',
        'catalog': <String>['a', 'b', 'c'],
      }),
    );
    expect(find.text('Known models: 3'), findsOneWidget);
  });

  testWidgets('catalog summary is 0 when catalog is not a list', (
    tester,
  ) async {
    await pumpEditor(
      tester,
      sections: withSection('stage-model', <String, dynamic>{
        'modelId': 'vrm-1',
        'catalog': 'nope',
      }),
    );
    expect(find.text('Known models: 0'), findsOneWidget);
  });

  // ------------------------------------------------------------------------
  // spine scalePos: null -> defaults,
  // non-Map -> null (fail), valid map preserved / clamped per axis
  // ------------------------------------------------------------------------

  testWidgets('spine scalePos absent yields default x/y/scale on save', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>).remove('scalePos');
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(find.text(_kInvalidError), findsNothing);
    expect(result.writes['spine']!['scalePos'], <String, dynamic>{
      'x': 0.0,
      'y': 0.0,
      'scale': 1.0,
    });
  });

  testWidgets('spine scalePos explicit null yields the same defaults', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['scalePos'] = null;
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['scalePos'], <String, dynamic>{
      'x': 0.0,
      'y': 0.0,
      'scale': 1.0,
    });
  });

  testWidgets('spine scalePos present but not a Map fails closed', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['scalePos'] = 42;
    final result = await pumpEditor(tester, sections: sections);

    // The placement fields fall back to their per-axis defaults in the UI.
    expect(fieldInitialValue(tester, 'Offset X (px)'), '0');
    expect(fieldInitialValue(tester, 'Scale'), '1');

    await tapSave(tester, 'Save Spine');

    expect(find.text(_kInvalidError), findsOneWidget);
    expect(result.writes, isEmpty);
  });

  testWidgets('valid scalePos map is preserved incl. unknown keys', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['scalePos'] =
        <String, dynamic>{'x': 5.0, 'y': -3.0, 'scale': 2.0, 'note': 'keep'};
    final result = await pumpEditor(tester, sections: sections);

    expect(fieldInitialValue(tester, 'Offset X (px)'), '5');
    expect(fieldInitialValue(tester, 'Offset Y (px)'), '-3');
    expect(fieldInitialValue(tester, 'Scale'), '2');

    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['scalePos'], <String, dynamic>{
      'x': 5.0,
      'y': -3.0,
      'scale': 2.0,
      'note': 'keep',
    });

    final fps = find.descendant(
      of: find.widgetWithText(Card, 'Spine'),
      matching: fieldByLabel('Max FPS (0 = unlimited)'),
    );
    await tester.ensureVisible(fps);
    await tester.enterText(fps, '144');
    await tester.pumpAndSettle();
    await editField(tester, 'Offset X (px)', '-12.5');
    await tapSave(tester, 'Save Spine');

    final saved = result.writes['spine']!;
    expect(saved['maxFps'], isA<int>());
    expect(saved['maxFps'], 144);
    expect(saved['scalePos'], <String, dynamic>{
      'x': -12.5,
      'y': -3.0,
      'scale': 2.0,
      'note': 'keep',
    });
  });

  testWidgets('scalePos axes clamp independently into range on save', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['scalePos'] =
        <String, dynamic>{'x': 200000.0, 'y': -200000.0, 'scale': 99.0};
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['scalePos'], <String, dynamic>{
      'x': 100000.0,
      'y': -100000.0,
      'scale': 8.0,
    });
  });

  // ------------------------------------------------------------------------
  // Numeric text parse: clamp to min/max, unparseable ignored.
  // Server-side non-num / non-finite values fall back to the editor defaults.
  // ------------------------------------------------------------------------

  testWidgets('typed value above max clamps to max before write', (
    tester,
  ) async {
    final result = await pumpEditor(tester, sections: baseSections());

    await editField(tester, 'Render scale', '999');
    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['renderScale'], 8.0);
  });

  testWidgets('typed value below min clamps to min before write', (
    tester,
  ) async {
    final result = await pumpEditor(tester, sections: baseSections());

    await editField(tester, 'Render scale', '0');
    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['renderScale'], 0.1);
  });

  testWidgets('unparseable typed text is ignored, old value kept', (
    tester,
  ) async {
    final result = await pumpEditor(tester, sections: baseSections());

    // '-' passes the input formatter but double.tryParse('-') is null, so
    // the draft keeps the loaded 0.5.
    await editField(tester, 'Follow speed', '-');
    await tapSave(tester, 'Save Live2D');

    expect(find.text(_kInvalidError), findsNothing);
    expect(result.writes['live2d']!['live2dFollowSpeed'], 0.5);
  });

  testWidgets('non-finite server numeric falls back to the default', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['renderScale'] =
        double.infinity;
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['renderScale'], 1.0);
  });

  testWidgets('non-numeric server numeric falls back to the default', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['mixDuration'] = 'abc';
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['mixDuration'], 0.2);
  });

  testWidgets('out-of-range int server value clamps on save', (tester) async {
    final sections = baseSections();
    (sections['spine'] as Map<String, dynamic>)['maxFps'] = 999999;
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Spine');

    expect(result.writes['spine']!['maxFps'], 100000);
  });

  testWidgets('negative int server value clamps to min on save', (
    tester,
  ) async {
    final sections = baseSections();
    (sections['live2d'] as Map<String, dynamic>)['live2dMaxFps'] = -5;
    final result = await pumpEditor(tester, sections: sections);

    await tapSave(tester, 'Save Live2D');

    expect(result.writes['live2d']!['live2dMaxFps'], 0);
  });

  testWidgets('_fmt: integral values render without decimals, others raw', (
    tester,
  ) async {
    await pumpEditor(tester, sections: baseSections());

    expect(fieldInitialValue(tester, 'Render scale'), '1');
    expect(fieldInitialValue(tester, 'Follow speed'), '0.5');
    expect(fieldInitialValue(tester, 'Mix duration (s)'), '0.2');
  });
}
