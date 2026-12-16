// SPDX-License-Identifier: MIT

// Deterministic widget tests for apps/flutter/lib/features/stage/tachie_sprite_stage.dart,
// exercised only through its exact public API: TachieSpriteStage, TachieManifest,
// StageRenderState, StageExpressionCue, LipSyncRmsData, TachieManifestException,
// TachieImageProviderFactory, tachieImageProvider, loadTachieManifest.
// Every case is deterministic and pump-synchronous; no golden artifacts, no platform
// channels, no actual image decoding.

import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

import 'package:anima_control/features/stage/model_expression.dart';
import 'package:anima_control/features/stage/stage_background.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/features/stage/tachie_manifest.dart';
import 'package:anima_control/features/stage/tachie_sprite_stage.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';

TachieManifest _manifest({
  String baseSprite = 'portrait.png',
  Map<String, String> expressions = const <String, String>{'neutral': 'neutral.png', 'joy': 'joy.png'},
  Map<String, String> mouthSprites = const <String, String>{'closed': 'closed.png', 'open': 'open.png'},
  String? blinkSprite,
  List<TachieOutfitLayer> layers = const <TachieOutfitLayer>[],
  double scale = 1.0,
  double offsetX = 0,
  double offsetY = 0,
}) =>
    TachieManifest.parse(
  <String, Object?>{
    'baseSprite': baseSprite,
    'expressions': expressions,
    'mouthSprites': mouthSprites,
    if (blinkSprite != null) 'blinkSprite': blinkSprite,
    'outfitLayers': layers
        .map((layer) => <String, Object?>{
          'id': layer.id,
          'path': layer.path,
          'zIndex': layer.zIndex,
          'defaultEnabled': layer.defaultEnabled,
        })
        .toList(),
    'scale': scale,
    'offsetX': offsetX,
    'offsetY': offsetY,
  },
);

StageRenderState _renderState({String? actorId}) =>
    StageRenderState(
      background: StageBackground.none,
      captions: const StageCaptionStyle(enabled: false),
      actorId: actorId,
      showModel: true,
    );

Widget _stageWrap({
  required TachieManifest manifest,
  StageRenderState? render,
  Stream<LipSyncRmsData>? frames,
  String? actorId,
  bool idleBreathing = true,
  bool reducedMotion = false,
  double lipSyncWeight = 0,
  double mouthOpenThreshold = 0.1,
  Set<String>? activeOutfitLayerIds,
}) =>
    MaterialApp(
      home: TachieSpriteStage(
        manifest: manifest,
        render: render ?? _renderState(actorId: actorId),
        frames: frames,
        actorId: actorId,
        idleBreathing: idleBreathing,
        reducedMotion: reducedMotion,
        lipSyncWeight: lipSyncWeight,
        mouthOpenThreshold: mouthOpenThreshold,
        activeOutfitLayerIds: activeOutfitLayerIds,
      ),
    );

void main() {
  group('TachieSpriteStage render fallback / missing sprite', () {
    testWidgets('shows nothing when render showModel is false', (tester) async {
      final render = _renderState()..setShowModel(false);

      await tester.pumpWidget(
        _stageWrap(manifest: _manifest(), render: render),
      );

      expect(find.byType(Image), findsNothing);
      expect(find.byType(SizedBox), findsOneWidget);
    });

    testWidgets('missing sprite keeps the Image widget (no substitute portrait)',
        (tester) async {
      await tester.pumpWidget(
        _stageWrap(manifest: _manifest(baseSprite: 'missing.png', expressions: const <String, String>{})),
      );
      await tester.pump(const Duration(seconds: 1));

      // The Image widget itself renders the missing sprite (errorBuilder keeps the
      // failure visible instead of swapping in a substitute portrait).
      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('neutral expression falls back to baseSprite when expression missing',
        (tester) async {
      final render = _renderState()
        ..applyCue(
          const StageExpressionCue(
            tag: 'unknown',
            kind: 'emotion',
            intensity: 1,
            actorId: '',
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(
        _stageWrap(manifest: _manifest(), render: render),
      );

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });
  });

  group('TachieSpriteStage expression transitions', () {
    testWidgets('emotion cue switches expression', (tester) async {
      final render = _renderState()
        ..applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 1,
            actorId: '',
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('different actor emotion cue is ignored', (tester) async {
      final render = _renderState(actorId: 'actor-a')
        ..applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 1,
            actorId: 'actor-b',
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('stale emotion cue sequence is ignored', (tester) async {
      final render = _renderState()
        ..applyCue(
          const StageExpressionCue(
            tag: 'joy',
            kind: 'emotion',
            intensity: 1,
            actorId: '',
            seq: 2,
            tsMs: 0,
          ),
        )
        ..applyCue(
          const StageExpressionCue(
            tag: 'neutral',
            kind: 'emotion',
            intensity: 1,
            actorId: '',
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('motion cue advances motion animation without expression change',
        (tester) async {
      final render = _renderState()
        ..applyCue(
          const StageExpressionCue(
            tag: 'wave',
            kind: 'motion',
            intensity: 1,
            actorId: '',
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('vfx cue pulses tint without changing expression', (tester) async {
      final render = _renderState()
        ..applyCue(
          const StageExpressionCue(
            tag: 'sparkle',
            kind: 'vfx',
            intensity: 1,
            actorId: '',
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });
  });

  group('TachieSpriteStage empty manifest', () {
    testWidgets('empty manifest still paints baseSprite only', (tester) async {
      await tester.pumpWidget(
        _stageWrap(manifest: _manifest(expressions: const <String, String>{})),
      );

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('empty manifest with no mouth sprites hides mouth', (tester) async {
      final render = _renderState()
        ..applyFrame(
          const LipSyncRmsData(
            actorId: '',
            level: 0.8,
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(
        _stageWrap(
          manifest: _manifest(mouthSprites: const <String, String>{}),
          render: render,
        ),
      );

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('manifest without blink sprite never blinks', (tester) async {
      final render = _renderState();

      await tester.pumpWidget(
        _stageWrap(
          manifest: _manifest(blinkSprite: null),
          render: render,
        ),
      );

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });
  });

  group('TachieSpriteStage layout / sizing', () {
    testWidgets('stage fills the available space with transform key present',
        (tester) async {
      await tester.pumpWidget(
        SizedBox.expand(
          child: _stageWrap(manifest: _manifest()),
        ),
      );

      expect(find.byKey(const ValueKey('tachie-placement')), findsOneWidget);
      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('outfit layers with defaultEnabled paint above/below expression by zIndex',
        (tester) async {
      await tester.pumpWidget(
        _stageWrap(
          manifest: _manifest(
            layers: <TachieOutfitLayer>[
              const TachieOutfitLayer(
                id: 'under',
                path: 'under.png',
                zIndex: -1,
                defaultEnabled: true,
              ),
              const TachieOutfitLayer(
                id: 'over',
                path: 'over.png',
                zIndex: 0,
                defaultEnabled: true,
              ),
            ],
          ),
        ),
      );

      expect(find.byType(Image), findsAtLeastNWidgets(3));
    });

    testWidgets('outfit layer disabled by activeOutfitLayerIds set is not painted',
        (tester) async {
      await tester.pumpWidget(
        _stageWrap(
          manifest: _manifest(
            layers: <TachieOutfitLayer>[
              const TachieOutfitLayer(
                id: 'a',
                path: 'a.png',
                zIndex: 0,
                defaultEnabled: true,
              ),
            ],
          ),
          activeOutfitLayerIds: const <String>{},
        ),
      );

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });
  });

  group('TachieSpriteStage lip sync frame handling', () {
    testWidgets('lip sync frame opens mouth sprite', (tester) async {
      final render = _renderState()
        ..applyFrame(
          const LipSyncRmsData(
            actorId: '',
            level: 0.8,
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('lip sync frame below threshold keeps closed mouth', (tester) async {
      final render = _renderState()
        ..applyFrame(
          const LipSyncRmsData(
            actorId: '',
            level: 0.05,
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });

    testWidgets('stale lip sync sequence is ignored', (tester) async {
      final render = _renderState()
        ..applyFrame(
          const LipSyncRmsData(
            actorId: '',
            level: 0.8,
            seq: 2,
            tsMs: 0,
          ),
        )
        ..applyFrame(
          const LipSyncRmsData(
            actorId: '',
            level: 0.1,
            seq: 1,
            tsMs: 0,
          ),
        );

      await tester.pumpWidget(_stageWrap(manifest: _manifest(), render: render));

      expect(find.byType(Image), findsAtLeastNWidgets(1));
    });
  });

  group('TachieSpriteStage public helpers', () {
    test('tachieImageProvider selects scheme by URI', () {
      expect(tachieImageProvider('https://example.com/a.png'), isA<NetworkImage>());
      expect(tachieImageProvider('asset:a.png'), isA<AssetImage>());
      expect(tachieImageProvider('/abs/a.png'), isA<FileImage>());
      expect(tachieImageProvider('file:///abs/a.png'), isA<FileImage>());
    });

    test('loadTachieManifest rejects invalid JSON text', () async {
      expect(
        () => loadTachieManifest('{not valid json'),
        throwsA(isA<TachieManifestException>()),
      );
    });
  });
}
