// SPDX-License-Identifier: MIT

import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/tachie_manifest.dart';
import 'package:anima_control/features/stage/tachie_sprite_stage.dart';

const _pngBase64 =
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a8X8AAAAASUVORK5CYII=';
final List<int> _pngBytes = base64Decode(_pngBase64);

String _writePng(Directory dir, String name) {
  final file = File('${dir.path}/$name')..writeAsBytesSync(_pngBytes);
  return file.path;
}

LipSyncRmsData _frame(double level, int seq) => LipSyncRmsData(
  actorId: 'a',
  level: level,
  seq: seq,
  tsMs: seq,
);

Finder _sprite(String path) => find.byKey(ValueKey('tachie-sprite:$path'));

Future<void> _settle(WidgetTester tester) async {
  await tester.pump();
  await tester.pump();
  await tester.pump();
}

void main() {
  testWidgets('base sprite renders from disk without error', (tester) async {
    final dir = Directory.systemTemp.createTempSync('jr50_tachie_base_');
    addTearDown(() => dir.deleteSync(recursive: true));
    final base = _writePng(dir, 'base.png');
    final manifest = TachieManifest.parse({'baseSprite': base});

    await tester.pumpWidget(MaterialApp(home: SizedBox(
      width: 300,
      height: 400,
      child: TachieSpriteStage(manifest: manifest),
    )));

    await _settle(tester);
    expect(_sprite(base), findsOneWidget);
    expect(find.textContaining('could not be loaded'), findsNothing);
  });

  testWidgets('expression switch changes visible sprite cleanly', (tester) async {
    final dir = Directory.systemTemp.createTempSync('jr50_tachie_expr_');
    addTearDown(() => dir.deleteSync(recursive: true));
    final base = _writePng(dir, 'base.png');
    final happy = _writePng(dir, 'happy.png');
    final neutral = _writePng(dir, 'neutral.png');
    final render = StageRenderState();
    addTearDown(render.dispose);
    final manifest = TachieManifest.parse({
      'baseSprite': base,
      'expressions': {'neutral': neutral, 'happy': happy},
    });

    await tester.pumpWidget(MaterialApp(home: MediaQuery(
      data: const MediaQueryData(disableAnimations: true),
      child: TickerMode(enabled: true, child: SizedBox(
        width: 300,
        height: 400,
        child: TachieSpriteStage(manifest: manifest, render: render),
      )),
    )));
    await _settle(tester);
    expect(_sprite(neutral), findsOneWidget);
    expect(_sprite(happy), findsNothing);

    render.applyCue(const StageExpressionCue(
      tag: 'happy', kind: 'emotion', intensity: 0.8, actorId: 'a', seq: 1, tsMs: 1,
    ));
    await _settle(tester);
    expect(_sprite(happy), findsOneWidget);
    expect(_sprite(neutral), findsNothing);

    render.applyCue(const StageExpressionCue(
      tag: 'neutral', kind: 'emotion', intensity: 0.8, actorId: 'a', seq: 2, tsMs: 2,
    ));
    await _settle(tester);
    expect(_sprite(neutral), findsOneWidget);
    expect(_sprite(happy), findsNothing);
  });

  testWidgets('mouth opens above threshold and closes at zero', (tester) async {
    final dir = Directory.systemTemp.createTempSync('jr50_tachie_mouth_');
    addTearDown(() => dir.deleteSync(recursive: true));
    final base = _writePng(dir, 'base.png');
    final closed = _writePng(dir, 'closed.png');
    final open = _writePng(dir, 'open.png');
    final render = StageRenderState();
    addTearDown(render.dispose);
    final frames = StreamController<LipSyncRmsData>();
    addTearDown(frames.close);
    final manifest = TachieManifest.parse({
      'baseSprite': base,
      'mouthSprites': {'closed': closed, 'open': open},
    });

    await tester.pumpWidget(MaterialApp(home: MediaQuery(
      data: const MediaQueryData(disableAnimations: true),
      child: TickerMode(enabled: true, child: SizedBox(
        width: 300,
        height: 400,
        child: TachieSpriteStage(
          manifest: manifest,
          render: render,
          frames: frames.stream,
          actorId: 'a',
        ),
      )),
    )));
    await _settle(tester);
    expect(_sprite(closed), findsOneWidget);
    expect(_sprite(open), findsNothing);

    frames.add(_frame(0.5, 1));
    await _settle(tester);
    expect(_sprite(open), findsOneWidget);
    expect(_sprite(closed), findsNothing);

    frames.add(_frame(0, 2));
    await _settle(tester);
    expect(_sprite(closed), findsOneWidget);
    expect(_sprite(open), findsNothing);
  });

  testWidgets('outfit layers show and hide overlay sprite', (tester) async {
    final dir = Directory.systemTemp.createTempSync('jr50_tachie_outfit_');
    addTearDown(() => dir.deleteSync(recursive: true));
    final base = _writePng(dir, 'base.png');
    final coat = _writePng(dir, 'coat.png');
    final hat = _writePng(dir, 'hat.png');
    final render = StageRenderState();
    addTearDown(render.dispose);
    final manifest = TachieManifest.parse({
      'baseSprite': base,
      'outfitLayers': [
        {'id': 'coat', 'path': coat, 'zIndex': 4, 'defaultEnabled': true},
        {'id': 'hat', 'path': hat, 'zIndex': 8, 'defaultEnabled': false},
      ],
    });

    Widget stage(Set<String>? active) => MaterialApp(home: MediaQuery(
      data: const MediaQueryData(disableAnimations: true),
      child: TickerMode(enabled: true, child: SizedBox(
        width: 300,
        height: 400,
        child: TachieSpriteStage(
          manifest: manifest,
          render: render,
          activeOutfitLayerIds: active,
        ),
      )),
    ));

    await tester.pumpWidget(stage(null));
    await _settle(tester);
    expect(_sprite(coat), findsOneWidget);
    expect(_sprite(hat), findsNothing);

    await tester.pumpWidget(stage({'hat'}));
    await _settle(tester);
    expect(_sprite(hat), findsOneWidget);
    expect(_sprite(coat), findsNothing);

    await tester.pumpWidget(stage({'coat', 'hat'}));
    await _settle(tester);
    expect(_sprite(coat), findsOneWidget);
    expect(_sprite(hat), findsOneWidget);
  });

  testWidgets('disposing with active animations completes without pending-timer errors', (
    tester,
  ) async {
    final dir = Directory.systemTemp.createTempSync('jr50_tachie_dispose_');
    addTearDown(() => dir.deleteSync(recursive: true));
    final base = _writePng(dir, 'base.png');
    final manifest = TachieManifest.parse({'baseSprite': base});

    await tester.pumpWidget(MaterialApp(home: SizedBox(
      width: 300,
      height: 400,
      child: TachieSpriteStage(manifest: manifest, idleBreathing: true),
    )));
    await _settle(tester);
    await tester.pump(const Duration(seconds: 1));

    await tester.pumpWidget(const SizedBox.shrink());
  });
}
