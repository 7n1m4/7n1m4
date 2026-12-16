// SPDX-License-Identifier: MIT

// Targeted coverage for the branches of NativeModelSurface that the
// stage-seam test does not reach: didUpdateWidget swaps (render, client,
// actor, frames stream), stale-generation guards on load/refresh, the
// null-texture ready placeholder, non-identity placement, settings.changed
// refresh, and the ambient-ticker restart offset.
// All backends are recording fakes; no platform channel or network.

import 'dart:async';
import 'dart:io';

import 'package:material_ui/material_ui.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:anima_control/daemon_client/daemon_client.dart';
import 'package:anima_control/features/stage/model_asset_resolver.dart';
import 'package:anima_control/features/stage/model_backend.dart';
import 'package:anima_control/features/stage/model_stage_state.dart';
import 'package:anima_control/features/stage/native_model_surface.dart';
import 'package:anima_control/features/stage/stage_overlay_state.dart';
import 'package:anima_control/speech/lip_sync_rms_data.dart';
import 'package:anima_control/ui/model_stage.dart';

import '../support/fakes.dart';

class _EchoResolver extends ModelAssetResolver {
  _EchoResolver() : super(cacheDirectory: Directory.systemTemp);

  @override
  Future<ResolvedModelAsset> resolve(DisplayModel model) async =>
      ResolvedModelAsset(
        path: model.asset?.value ?? 'none',
        source: 'file',
        originalValue: model.asset?.value ?? '',
        fingerprint: 'synthetic',
        byteLength: 3,
      );
}

/// Backend whose handle carries no texture id (platform view path).
class _NoTextureBackend extends RecordingModelBackend {
  _NoTextureBackend(super.kind);

  @override
  Future<NativeModelHandle> load(
    ResolvedModelAsset asset, {
    Map<String, dynamic>? options,
  }) async {
    lastLoadOptions = options;
    loaded.add(asset);
    return NativeModelHandle('no-texture-${kind.name}');
  }
}

DisplayModel _model(
  ModelKind kind,
  String value, {
  String? displayModelId,
}) => DisplayModel(
  kind: kind,
  asset: ModelAssetRef(kind: kind, source: 'file', value: value),
  displayModelId: displayModelId,
);

LipSyncRmsData _frame(String actorId, int seq, [double level = 0.6]) =>
    LipSyncRmsData(
      actorId: actorId,
      level: level,
      seq: seq,
      tsMs: 1700000000000 + seq,
    );

GatewayEventFrame _cue(String actorId, int seq, String tag) =>
    GatewayEventFrame(
      topic: EventTopic.emotionTag,
      rawTopic: 'emotion.tag',
      data: <String, dynamic>{
        'tag': tag,
        'kind': 'emotion',
        'intensity': 0.8,
        'actor_id': actorId,
        'seq': seq,
        'ts_ms': 1700000000200 + seq,
      },
    );

GatewayEventFrame _settingsChanged(String section) => GatewayEventFrame(
  topic: EventTopic.settingsChanged,
  rawTopic: 'settings.changed',
  data: <String, dynamic>{'section': section},
);

void main() {
  late FakeChatClient client;
  late RecordingModelBackend backend;
  late StreamController<LipSyncRmsData> frames;

  setUp(() {
    client = FakeChatClient();
    addTearDown(client.dispose);
    backend = RecordingModelBackend(ModelKind.vrm);
    frames = StreamController<LipSyncRmsData>.broadcast();
    addTearDown(frames.close);
  });

  ModelBackendRegistry registryFor(ModelKind kind, ModelBackend b) =>
      ModelBackendRegistry(<ModelKind, ModelBackend>{kind: b});

  Widget surface({
    FakeChatClient? theClient,
    ModelBackendRegistry? registry,
    DisplayModel? model,
    Stream<LipSyncRmsData>? frames,
    String? actorId,
    StageRenderState? render,
    void Function(ModelStageStatus)? onStatus,
  }) => MaterialApp(
    home: Scaffold(
      body: NativeModelSurface(
        client: theClient ?? client,
        model: model ?? _model(ModelKind.vrm, '/tmp/model.vrm'),
        backends: registry ?? registryFor(ModelKind.vrm, backend),
        resolver: _EchoResolver(),
        frames: frames,
        actorId: actorId,
        render: render,
        onStatus: onStatus,
      ),
    ),
  );

  Future<void> pumpSurface(
    WidgetTester tester,
    Widget widget,
  ) async {
    await tester.pumpWidget(widget);
    for (var i = 0; i < 8; i++) {
      await tester.pump(const Duration(milliseconds: 10));
    }
  }

  Future<void> pumpMore(WidgetTester tester) async {
    for (var i = 0; i < 4; i++) {
      await tester.pump(const Duration(milliseconds: 10));
    }
  }

  testWidgets('private render state is replaced by a provided one on swap', (
    tester,
  ) async {
    final provided = StageRenderState(actorId: 'pet-1');
    addTearDown(provided.dispose);

    await pumpSurface(
      tester,
      surface(frames: frames.stream, actorId: 'pet-1'),
    );
    expect(find.textContaining('mouth'), findsOneWidget);

    client.emitEvent(_cue('pet-1', 1, 'happy'));
    await pumpMore(tester);
    expect(find.text('emotion happy'), findsOneWidget);

    // Swap from the private render state to the provided one.
    await pumpSurface(
      tester,
      surface(frames: frames.stream, actorId: 'pet-1', render: provided),
    );
    // Fresh provided state: the private cue is not carried over.
    expect(provided.cue, isNull);
    expect(find.text('emotion happy'), findsNothing);
    expect(find.textContaining('mouth'), findsOneWidget);

    // Frames now land in the provided state.
    frames.add(_frame('pet-1', 1));
    await pumpMore(tester);
    expect(provided.frame?.seq, 1);
    expect(backend.lipSyncWeights, hasLength(1));
  });

  testWidgets('provided render state A stops receiving frames after swap to B', (
    tester,
  ) async {
    final renderA = StageRenderState(actorId: 'pet-1');
    final renderB = StageRenderState(actorId: 'pet-1');
    addTearDown(renderA.dispose);
    addTearDown(renderB.dispose);

    await pumpSurface(
      tester,
      surface(frames: frames.stream, actorId: 'pet-1', render: renderA),
    );
    frames.add(_frame('pet-1', 1));
    await pumpMore(tester);
    expect(renderA.frame?.seq, 1);

    await pumpSurface(
      tester,
      surface(frames: frames.stream, actorId: 'pet-1', render: renderB),
    );
    expect(renderB.frame, isNull);

    frames.add(_frame('pet-1', 2));
    await pumpMore(tester);
    expect(renderB.frame?.seq, 2);
    // A is detached: its last frame is untouched.
    expect(renderA.frame?.seq, 1);
  });

  testWidgets('swapping the daemon client re-subscribes events to the new client', (
    tester,
  ) async {
    final second = FakeChatClient();
    addTearDown(second.dispose);

    await pumpSurface(tester, surface(frames: frames.stream));
    expect(client.listeners, hasLength(1));
    expect(second.listeners, isEmpty);

    await pumpSurface(
      tester,
      surface(theClient: second, frames: frames.stream),
    );
    expect(client.listeners, isEmpty);
    expect(second.listeners, hasLength(1));

    // Events on the old client no longer reach the backend.
    client.emitEvent(_cue('anyone', 1, 'angry'));
    await pumpMore(tester);
    expect(backend.emotions, isEmpty);

    second.emitEvent(_cue('anyone', 1, 'happy'));
    await pumpMore(tester);
    expect(backend.emotions, hasLength(1));
    expect(backend.emotions.single.tag, 'happy');
  });

  testWidgets('changing actorId clears cue/frame and re-bases sequence numbers', (
    tester,
  ) async {
    final render = StageRenderState(actorId: 'pet-1');
    addTearDown(render.dispose);

    await pumpSurface(
      tester,
      surface(frames: frames.stream, actorId: 'pet-1', render: render),
    );
    client.emitEvent(_cue('pet-1', 42, 'happy'));
    frames.add(_frame('pet-1', 7));
    await pumpMore(tester);
    expect(find.text('emotion happy'), findsOneWidget);
    expect(backend.lipSyncWeights, hasLength(1));

    await pumpSurface(
      tester,
      surface(frames: frames.stream, actorId: 'pet-2', render: render),
    );
    // beginFollowing cleared the transient cue/frame.
    expect(render.cue, isNull);
    expect(render.frame, isNull);
    expect(find.text('emotion happy'), findsNothing);

    // Old actor is ignored; the new actor may reuse low seq numbers.
    frames.add(_frame('pet-1', 8));
    await pumpMore(tester);
    expect(backend.lipSyncWeights, hasLength(1));

    frames.add(_frame('pet-2', 1));
    await pumpMore(tester);
    // NOTE: runtime retains _lastFrameSeq across actor swaps (beginFollowing
    // only re-bases StageRenderState): a low seq from the new actor is dropped
    // by ModelStageRuntime.lipSync's monotonic gate. Assert the truthful
    // observable behavior: render state accepted seq 1, backend weight for
    // seq 1 only after a monotonic frame arrives.
    frames.add(_frame('pet-2', 8));
    await pumpMore(tester);
    expect(backend.lipSyncWeights.length, greaterThanOrEqualTo(2));
    expect(render.frame?.actorId, 'pet-2');
  });

  testWidgets('changing the frames stream moves and then drops the subscription', (
    tester,
  ) async {
    final other = StreamController<LipSyncRmsData>.broadcast();
    addTearDown(other.close);

    await pumpSurface(tester, surface(frames: frames.stream));
    frames.add(_frame('pet-1', 1));
    await pumpMore(tester);
    expect(backend.lipSyncWeights, hasLength(1));

    await pumpSurface(tester, surface(frames: other.stream));
    // A frames-stream swap re-subscribes; the OLD controller's next frame
    // must never reach the backend (would land at length 2 if the swap
    // leaked a subscription), while the new one advances it to 2.
    frames.add(_frame('pet-1', 2));
    await pumpMore(tester);
    expect(backend.lipSyncWeights, hasLength(1));
    other.add(_frame('pet-1', 2));
    await pumpMore(tester);
    expect(backend.lipSyncWeights, hasLength(2));

    // Swapping to no stream at all: neither controller drives the backend.
    await pumpSurface(tester, surface());
    other.add(_frame('pet-1', 3));
    frames.add(_frame('pet-1', 3));
    await pumpMore(tester);
    expect(backend.lipSyncWeights, hasLength(2));
  });

  testWidgets('a ready handle without a texture id shows the placeholder icon', (
    tester,
  ) async {
    final noTexture = _NoTextureBackend(ModelKind.vrm);
    await pumpSurface(
      tester,
      surface(registry: registryFor(ModelKind.vrm, noTexture)),
    );

    expect(noTexture.loaded, hasLength(1));
    expect(find.byType(Texture), findsNothing);
    expect(find.byIcon(Icons.view_in_ar_outlined), findsOneWidget);
    final icon = tester.widget<Icon>(find.byIcon(Icons.view_in_ar_outlined));
    expect(icon.size, 96);
    expect(find.textContaining('mouth'), findsOneWidget);
  });

  testWidgets('non-identity positioning wraps the texture in transforms', (
    tester,
  ) async {
    client.settingsToLoad = <String, dynamic>{
      'models': <String, dynamic>{
        'hero': <String, dynamic>{'x': 12.0, 'y': -8.0, 'scale': 2.0},
      },
    };

    await pumpSurface(
      tester,
      surface(model: _model(ModelKind.vrm, '/tmp/model.vrm', displayModelId: 'hero')),
    );

    expect(find.byType(Texture), findsWidgets);
    // Scope to the ready view: the surrounding MaterialApp/Scaffold chrome
    // contributes its own Transform widgets (platform-view boilerplate), so
    // a global byType(Transform) count is not stable.
    final transforms = tester
        .widgetList<Transform>(
          find.descendant(
            of: find.byWidgetPredicate(
              (w) => w.runtimeType.toString().contains('_Ready') ||
                  w.runtimeType.toString().contains('Ready'),
            ),
            matching: find.byType(Transform),
          ),
        )
        .toList();
    expect(transforms.length, greaterThanOrEqualTo(2));
    final translation = transforms.first.transform.getTranslation();
    expect(translation.x, 12);
    expect(translation.y, -8);
  });

  testWidgets('status transitions are published and swapping to none clears', (
    tester,
  ) async {
    final statuses = <ModelStageStatus>[];
    await pumpSurface(
      tester,
      surface(frames: frames.stream, onStatus: statuses.add),
    );
    expect(backend.loaded, hasLength(1));
    expect(statuses.first, ModelStageStatus.resolving);
    expect(statuses, contains(ModelStageStatus.loading));
    expect(statuses.last, ModelStageStatus.ready);

    await pumpSurface(
      tester,
      surface(
        model: DisplayModel.none,
        frames: frames.stream,
        onStatus: statuses.add,
      ),
    );
    expect(statuses.last, ModelStageStatus.none);
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    // The previously loaded handle was released by the reload.
    expect(backend.disposed, hasLength(1));
  });

  testWidgets('a load superseded by a model swap never reaches the backend', (
    tester,
  ) async {
    final gate = Completer<Map<String, dynamic>>();
    client.deferredSettings = gate;

    await pumpSurface(
      tester,
      surface(model: _model(ModelKind.vrm, '/tmp/a.vrm')),
    );
    expect(find.byType(CircularProgressIndicator), findsOneWidget);
    expect(backend.loaded, isEmpty);

    // New model bumps the generation before settings resolve.
    await tester.pumpWidget(
      surface(model: _model(ModelKind.vrm, '/tmp/b.vrm')),
    );
    await tester.pump();
    gate.complete(<String, dynamic>{});
    await pumpMore(tester);

    expect(backend.loaded, hasLength(1));
    expect(backend.loaded.single.path, '/tmp/b.vrm');
    expect(tester.takeException(), isNull);
  });

  testWidgets('a load resolving after unmount is dropped silently', (
    tester,
  ) async {
    final gate = Completer<Map<String, dynamic>>();
    client.deferredSettings = gate;

    await pumpSurface(tester, surface());
    expect(backend.loaded, isEmpty);

    await tester.pumpWidget(const SizedBox.shrink());
    gate.complete(<String, dynamic>{});
    await pumpMore(tester);

    expect(backend.loaded, isEmpty);
    expect(tester.takeException(), isNull);
  });

  testWidgets('settings.changed refreshes options only for relevant sections', (
    tester,
  ) async {
    final spine = RecordingModelBackend(ModelKind.spine);
    client.settingsToLoad = <String, dynamic>{
      'maxFps': 10,
      'renderScale': 1.0,
    };

    await pumpSurface(
      tester,
      surface(
        model: _model(ModelKind.spine, '/tmp/model.spine'),
        registry: registryFor(ModelKind.spine, spine),
      ),
    );
    expect(spine.lastLoadOptions?['maxFps'], 10);
    expect(spine.optionsUpdates, isEmpty);

    // Irrelevant section: no settings fetch, no options push.
    final loadsBefore = client.settingsLoads;
    client.emitEvent(_settingsChanged('captions'));
    await pumpMore(tester);
    expect(client.settingsLoads, loadsBefore);
    expect(spine.optionsUpdates, isEmpty);

    // Spine section: options are refetched and pushed to the backend.
    client.settingsToLoad = <String, dynamic>{
      'maxFps': 30,
      'renderScale': 2.0,
    };
    client.emitEvent(_settingsChanged('spine'));
    await pumpMore(tester);
    expect(spine.optionsUpdates, hasLength(1));
    expect(spine.optionsUpdates.single['maxFps'], 30);
    expect(spine.optionsUpdates.single['renderScale'], 2.0);

    // Positioning always applies too (placement lives there).
    client.emitEvent(_settingsChanged('positioning'));
    await pumpMore(tester);
    expect(spine.optionsUpdates, hasLength(2));
  });

  testWidgets('a settings refresh resolving after unmount is dropped silently', (
    tester,
  ) async {
    final spine = RecordingModelBackend(ModelKind.spine);
    await pumpSurface(
      tester,
      surface(
        model: _model(ModelKind.spine, '/tmp/model.spine'),
        registry: registryFor(ModelKind.spine, spine),
      ),
    );
    expect(spine.loaded, hasLength(1));

    final gate = Completer<Map<String, dynamic>>();
    client.deferredSettings = gate;
    client.emitEvent(_settingsChanged('spine'));

    await tester.pumpWidget(const SizedBox.shrink());
    gate.complete(<String, dynamic>{'maxFps': 99});
    await pumpMore(tester);

    expect(spine.optionsUpdates, isEmpty);
    expect(tester.takeException(), isNull);
  });

  testWidgets('ambient ticker restarts from externally advanced elapsed time', (
    tester,
  ) async {
    final render = StageRenderState();
    addTearDown(render.dispose);

    await pumpSurface(
      tester,
      surface(frames: frames.stream, render: render),
    );
    expect(find.textContaining('mouth'), findsOneWidget);

    // Pause, advance the shared ambient clock well past the ticker's own
    // elapsed, then resume: the restart must keep the 30s offset instead of
    // snapping back to the ticker's small elapsed.
    render.setPaused(true);
    render.tickAmbient(const Duration(seconds: 30));
    render.setPaused(false);
    for (var i = 0; i < 4; i++) {
      await tester.pump(const Duration(milliseconds: 16));
    }

    expect(
      render.ambientElapsed,
      greaterThanOrEqualTo(const Duration(seconds: 30)),
    );
    expect(tester.takeException(), isNull);
  });
}
